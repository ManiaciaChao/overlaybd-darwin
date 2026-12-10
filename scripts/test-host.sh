#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p macos/build/module-cache
python3 scripts/check-localizations.py
cp -R macos/OverlayBDHost/en.lproj macos/OverlayBDHost/zh-Hans.lproj macos/build/
xcrun swiftc -target arm64-apple-macos26.0 -module-cache-path macos/build/module-cache \
    -parse-as-library macos/OverlayBDHost/Localization.swift macos/tests/HostLocalizationTests.swift \
    -o macos/build/host-localization-tests
macos/build/host-localization-tests
xcrun swiftc -target arm64-apple-macos26.0 -module-cache-path macos/build/module-cache \
    -parse-as-library macos/OverlayBDHost/Localization.swift macos/OverlayBDHost/Backend.swift macos/tests/HostBackendTests.swift \
    -o macos/build/host-backend-tests
macos/build/host-backend-tests
xcrun swiftc -target arm64-apple-macos26.0 -module-cache-path macos/build/module-cache \
    -parse-as-library macos/OverlayBDHost/Localization.swift macos/OverlayBDHost/Backend.swift macos/OverlayBDHost/LayerGraph.swift macos/OverlayBDHost/LibraryModel.swift \
    macos/tests/HostStartupTests.swift -o macos/build/host-startup-tests
macos/build/host-startup-tests
xcrun swiftc -target arm64-apple-macos26.0 -module-cache-path macos/build/module-cache \
    -parse-as-library macos/OverlayBDHost/Localization.swift macos/OverlayBDHost/Backend.swift \
    macos/OverlayBDHost/LayerGraph.swift macos/OverlayBDHost/LibraryModel.swift \
    macos/tests/HostRefreshTests.swift -o macos/build/host-refresh-tests
macos/build/host-refresh-tests
xcrun swiftc -target arm64-apple-macos26.0 -module-cache-path macos/build/module-cache \
    -parse-as-library macos/OverlayBDHost/Localization.swift macos/OverlayBDHost/Backend.swift macos/OverlayBDHost/LayerGraph.swift \
    macos/tests/HostGraphTests.swift -o macos/build/host-graph-tests
macos/build/host-graph-tests
for test_name in Compression StorageSampling; do
    xcrun swiftc -target arm64-apple-macos26.0 -module-cache-path macos/build/module-cache \
        -parse-as-library macos/OverlayBDHost/Localization.swift macos/OverlayBDHost/Backend.swift \
        macos/OverlayBDHost/LayerGraph.swift macos/OverlayBDHost/LibraryModel.swift \
        "macos/tests/Host${test_name}Tests.swift" -o "macos/build/host-${test_name}-tests"
    "macos/build/host-${test_name}-tests"
done
if [[ "${OBD_TEST_STORE:-0}" == 1 ]]; then
    xcrun swiftc -target arm64-apple-macos26.0 -module-cache-path macos/build/module-cache \
        -parse-as-library macos/OverlayBDHost/Localization.swift macos/OverlayBDHost/Backend.swift macos/OverlayBDHost/LayerGraph.swift \
        macos/OverlayBDHost/LibraryModel.swift macos/tests/HostGraphStoreTests.swift \
        -o macos/build/host-graph-store-tests
    macos/build/host-graph-store-tests
fi
if [[ "${OBD_TEST_STORAGE:-0}" == 1 ]]; then
    # Requires built CLI/daemon/worker tools, but no extension or disk mounts.
    xcrun swiftc -target arm64-apple-macos26.0 -module-cache-path macos/build/module-cache \
        -parse-as-library macos/OverlayBDHost/Localization.swift macos/OverlayBDHost/Backend.swift macos/tests/HostStorageTests.swift \
        -o macos/build/host-storage-tests
    macos/build/host-storage-tests
fi
if [[ "${OBD_TEST_MOUNTS:-0}" == 1 ]]; then
    # Requires a signed exported App and an already enabled compatible extension.
    # No system permission changes, forced detach, or deletion of test stores.
    # Set OBD_TEST_MOUNT_FOLDER to an existing writable folder on an external volume
    # that honors file ownership to exercise custom mount paths and remounting.
    xcrun swiftc -target arm64-apple-macos26.0 -module-cache-path macos/build/module-cache \
        -parse-as-library macos/OverlayBDHost/Localization.swift macos/OverlayBDHost/Backend.swift \
        macos/OverlayBDHost/LayerGraph.swift macos/OverlayBDHost/LibraryModel.swift macos/tests/HostIntegrationTests.swift \
        -o macos/build/host-integration-tests
    macos/build/host-integration-tests
fi
