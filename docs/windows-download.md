# Hull for Windows x64

Windows validation has covered Windows 11 25H2, build 26200. Extract the entire
ZIP into a per-user folder you can write to and open `hull-app.exe`. Keep the
`cua-driver` folder beside the executables. Hull stores your data in
`%LOCALAPPDATA%\Hull` by default. The CLI is `hull.exe`.

To copy the extracted release into a private per-user installation, open
PowerShell in the extracted folder and run `.\hull-app.exe --install-managed`.
Hull verifies the executable checksums, installs under
`%LOCALAPPDATA%\Hull Desktop\installed`, and starts that copy. This command
only creates a fresh installation. It refuses to overwrite an existing one.

If Windows reports missing `MSVCP140` or `VCRUNTIME140` files, install the
[Microsoft Visual C++ x64 Redistributable](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist/).

Check for Update identifies the Windows x64 download. In release builds Hull verifies the manifest against the publisher pin and checks that its digest matches the published archive checksum. To update manually, close
Hull, back up the data folder, and extract the newer ZIP into a new folder.
Read the release notes before opening it. A release that changes the alpha
database schema backs up the old database and opens a fresh one.

The release manifest is signed. Windows may still show a warning based on the
executable signature or reputation. Verify the ZIP against the release's
`SHA256SUMS.txt`. The `SHA256SUMS.txt` inside the ZIP covers its executables.

The macOS **Send to Hull** action lives in the system Services menu. On Windows,
run `hull-app.exe --quick-entry` to open the same floating composer. Add
`--text "selected text" --source-app "app name"` to quote text, or put file
paths after `--quick-entry` to attach them. If Hull is already open, the
launcher forwards the request to that session through its private local pipe.
The Windows launcher does not yet register an Explorer action or capture the
selection in another app automatically.
