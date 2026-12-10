use anyhow::{Context, Result, ensure};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

static BUNDLE: &[u8] = include_bytes!("../assets/device/windows-x64.zip");

pub(crate) fn directory() -> Option<PathBuf> {
    Some(
        dirs::data_local_dir()?
            .join("HermesDesktopLite")
            .join("runtime")
            .join(env!("LITE_DEVICE_RUNTIME_ID")),
    )
}

pub(crate) fn prepare(dir: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(io::Cursor::new(BUNDLE))?;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i)?;
        let name = file
            .enclosed_name()
            .context("Invalid bundled device runtime path")?;
        let path = dir.join(name);
        let size = file.size();
        let installed = || fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == size);
        if installed() {
            continue;
        }
        let parent = path.parent().context("Missing runtime directory")?;
        fs::create_dir_all(parent)?;
        let mut staged = tempfile::NamedTempFile::new_in(parent)?;
        ensure!(
            io::copy(&mut file, &mut staged)? == size,
            "Incomplete device runtime file"
        );
        if let Err(error) = staged.persist(&path) {
            // Another Lite instance may have published and started this executable.
            if !installed() {
                return Err(error.error).with_context(|| format!("Install {}", path.display()));
            }
        }
    }
    Ok(())
}
