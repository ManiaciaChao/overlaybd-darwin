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
        let result = h.unmap_blocks(0, 15 * MIB as u64 / 512).await;
        if codec == "none" {
            assert!(result.unwrap_err().to_string().contains("requires packed"));
        } else {
            result?;
        }
        h.flush().await?;
        // Flush publishes the mapping. Physical reclamation is asynchronous.
        if codec != "none" {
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
        if codec != "none" {
            expected[..15 * MIB].fill(0);
            assert!(before > after + 12 * MIB as u64);
        }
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
