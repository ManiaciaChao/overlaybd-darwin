#![cfg(target_os = "macos")]
use obd_core_adapter::{BlockImage, Geometry};
use std::{fs, io::Read, os::unix::fs::MetadataExt, path::Path};

fn allocated(p: &Path) -> std::io::Result<u64> {
    let m = p.symlink_metadata()?;
    if !m.is_dir() {
        return Ok(m.blocks() * 512);
    }
    fs::read_dir(p)?.try_fold(0, |n, e| Ok(n + allocated(&e?.path())?))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires APFS temporary storage with hole punching"]
async fn explicit_discard_releases_private_blocks() -> anyhow::Result<()> {
    const MIB: usize = 1024 * 1024;
    let g = Geometry {
        virtual_size: 32 * MIB as u64,
        logical_block_size: 512,
    };
    let mut data = vec![0; 16 * MIB];
    fs::File::open("/dev/urandom")?.read_exact(&mut data)?;
    for codec in ["none", "packed-lz4"] {
        let dir = tempfile::tempdir()?;
        let upper = dir.path().join("upper");
        let layer = dir.path().join("layer");
        BlockImage::create_upper_compressed(&upper, g, codec).await?;
        let h = BlockImage::open(&upper, &[], g, true).await?;
        h.write_at(0, &[77; 4096]).await?;
        h.restack_upper(&layer).await?;
        for (i, buf) in data.chunks(MIB).enumerate() {
            h.write_at((i * MIB) as u64, buf).await?;
        }
        h.flush().await?;
        let before = allocated(&upper)?;
        assert!(h.unmap_blocks(0, 65537).await.is_err());
        assert!(h.unmap_blocks(1, u64::MAX).await.is_err());
        assert!(h.unmap_blocks(u64::MAX, 1).await.is_err());
        assert_eq!(h.read_at(0, 4096).await?, data[..4096]);
        h.unmap_blocks(0, 15 * MIB as u64 / 512).await?;
        h.flush().await?;
        // Flush publishes the mapping. Physical reclamation is asynchronous.
        {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while allocated(&upper)? + 12 * MIB as u64 >= before
                && std::time::Instant::now() < deadline
            {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
        drop(h);
        let reopened = BlockImage::open(&upper, std::slice::from_ref(&layer), g, true).await?;
        let after = allocated(&upper)?;
        eprintln!("{codec} allocated bytes {before} -> {after}");
        let mut expected = data.clone();
        expected[..15 * MIB].fill(0);
        assert!(before > after + 12 * MIB as u64);
        for (i, buf) in expected.chunks(MIB).enumerate() {
            assert!(reopened.read_at((i * MIB) as u64, MIB).await? == buf);
        }
        let peer = dir.path().join("peer");
        BlockImage::create_upper(&peer, g).await?;
        let sibling = BlockImage::open(&peer, &[layer], g, true).await?;
        assert_eq!(sibling.read_at(0, 4096).await?, vec![77; 4096]);
    }
    Ok(())
}

#[tokio::test]
async fn hybrid_unmap_orders_writeback_and_partial_reuse() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let upper = dir.path().join("upper");
    let g = Geometry {
        virtual_size: 32 << 20,
        logical_block_size: 512,
    };
    BlockImage::create_upper(&upper, g).await?;
    let h = BlockImage::open(&upper, &[], g, true).await?;
    h.set_writeback_capacity(65536).await?;
    h.write_at(0, &[31; 16384]).await?;
    h.unmap_blocks(1, 30).await?;
    h.unmap_blocks(1, 30).await?;
    h.write_at(4097, &[77; 53]).await?;
    h.flush().await?;
    drop(h);
    let r = BlockImage::open(&upper, &[], g, false).await?;
    let mut expected = vec![31; 16384];
    expected[512..15872].fill(0);
    expected[4097..4150].fill(77);
    assert!(r.read_at(0, expected.len()).await? == expected);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a disposable APFS output cache with 16 GiB free"]
async fn hybrid_host_allocation_probe() -> anyhow::Result<()> {
    const CHUNK: usize = 4 << 20;
    const SIZE: u64 = 10 << 30;
    let cache = std::env::var("OBD_PROBE_CACHE")?;
    let dir = tempfile::Builder::new()
        .prefix("obd-space-")
        .tempdir_in(cache)?;
    let free = || -> anyhow::Result<u64> {
        let out = std::process::Command::new("df")
            .arg("-k")
            .arg(dir.path())
            .output()?;
        anyhow::ensure!(out.status.success());
        Ok(std::str::from_utf8(&out.stdout)?
            .lines()
            .last()
            .unwrap()
            .split_whitespace()
            .nth(3)
            .unwrap()
            .parse::<u64>()?
            * 1024)
    };
    let start = free()?;
    anyhow::ensure!(start >= 16 << 30);
    let g = Geometry {
        virtual_size: SIZE + CHUNK as u64,
        logical_block_size: 4096,
    };
    let upper = dir.path().join("upper");
    BlockImage::create_upper(&upper, g).await?;
    let h = BlockImage::open(&upper, &[], g, true).await?;
    let mut block = vec![0; CHUNK];
    let mut rng = fs::File::open("/dev/urandom")?;
    for offset in (0..SIZE).step_by(CHUNK) {
        if offset % (1 << 30) == 0 {
            anyhow::ensure!(free()? >= 7 << 30);
        }
        rng.read_exact(&mut block)?;
        h.write_at(offset, &block).await?;
    }
    h.write_at(SIZE, &[13; 4096]).await?;
    h.flush().await?;
    let before = allocated(&upper)?;
    let full = free()?;
    eprintln!("start={start} full={full} allocated={before}");
    h.unmap_blocks(0, SIZE / 4096).await?;
    h.flush().await?;
    drop(h);
    let after = allocated(&upper)?;
    let r = BlockImage::open(&upper, &[], g, false).await?;
    assert_eq!(r.read_at(SIZE, 4096).await?, vec![13; 4096]);
    for offset in (0..SIZE).step_by(CHUNK) {
        assert!(r.read_at(offset, CHUNK).await?.iter().all(|&x| x == 0));
    }
    eprintln!("after={} allocated={after}", free()?);
    assert!(before >= SIZE && after < 64 << 20);
    Ok(())
}

#[tokio::test]
async fn zero_write_masks_lower_without_freeing_neighbours() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let upper = dir.path().join("upper");
    let layer = dir.path().join("lower");
    let g = Geometry {
        virtual_size: 32 << 20,
        logical_block_size: 512,
    };
    BlockImage::create_upper(&upper, g).await?;
    let h = BlockImage::open(&upper, &[], g, true).await?;
    h.write_at(0, &vec![51; 1 << 20]).await?;
    h.restack_upper(&layer).await?;
    h.write_at(0, &vec![73; 1 << 20]).await?;
    h.flush().await?;
    let before = allocated(&upper)?;
    h.write_at(4096, &vec![0; 1 << 19]).await?;
    let mut mixed = vec![0; 65536];
    mixed[65535] = 7;
    h.write_at(1 << 19, &mixed).await?;
    h.flush().await?;
    drop(h);
    let r = BlockImage::open(&upper, &[layer], g, false).await?;
    let mut expected = vec![73; 1 << 20];
    expected[4096..(1 << 19)].fill(0);
    expected[(1 << 19)..(1 << 19) + 65536].copy_from_slice(&mixed);
    assert!(r.read_at(0, expected.len()).await? == expected);
    assert!(allocated(&upper)? + 256 * 1024 < before);
    Ok(())
}
