"""The fixed Windows updater ZIP order for packaging and publication."""

EXECUTABLES = (
    "hull-app.exe",
    "hull.exe",
    "hull-updater.exe",
    "cua-driver/cua-driver.exe",
    "cua-driver/cua-driver-uia.exe",
    "cua-driver/cua-cursor-theme.exe",
)
FILES = (*EXECUTABLES, "cua-driver/LICENSE", "cua-driver/THIRD_PARTY_NOTICES.md",
         "licenses/hound-3.5.1.txt", "LICENSE", "README.txt", "SHA256SUMS.txt")
