use crate::{
    config::AppResult,
    manager::{copy_tree, has_site_content, parse_registry, Manager},
    platform,
    server::{atomic_write, display},
};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const CHOICE_FILE: &str = "data-location.json";
const OWNED_FILE: &str = ".localdevbridge-data";
#[cfg(any(test, all(windows, not(debug_assertions))))]
const INSTALL_LOCATION_FILE: &str = "last-install-data.json";

pub fn initial_root(local: &Path) -> AppResult<PathBuf> {
    match saved_root(local, CHOICE_FILE)? {
        Some(root) => Ok(root),
        None => default_root(local),
    }
}

#[cfg(all(windows, not(debug_assertions)))]
fn default_root(local: &Path) -> AppResult<PathBuf> {
    let executable = std::env::current_exe().map_err(display)?;
    let installation = executable.parent().ok_or("无法确定应用安装目录。")?;
    installation_root(local, installation)
}

#[cfg(any(test, all(windows, not(debug_assertions))))]
fn installation_root(local: &Path, installation: &Path) -> AppResult<PathBuf> {
    let root = installation.join("data");
    match fs::symlink_metadata(&root) {
        Ok(_) if is_owned_root(&root) => {
            save_root(local, INSTALL_LOCATION_FILE, &root)?;
            return Ok(root);
        }
        Ok(_) => return Ok(saved_root(local, INSTALL_LOCATION_FILE)?.unwrap_or_else(|| local.to_path_buf())),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(display(error)),
    }
    let previous = saved_root(local, INSTALL_LOCATION_FILE)?;
    match tempfile::tempdir_in(installation) {
        Ok(probe) => drop(probe),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => return Ok(previous.unwrap_or_else(|| local.to_path_buf())),
        Err(error) => return Err(display(error)),
    }
    copy_data(previous.as_deref().unwrap_or(local), &root)?;
    save_root(local, INSTALL_LOCATION_FILE, &root)?;
    Ok(root)
}

#[cfg(not(all(windows, not(debug_assertions))))]
fn default_root(local: &Path) -> AppResult<PathBuf> {
    Ok(local.to_path_buf())
}

pub fn change(manager: &mut Manager, parent: &Path, local: &Path, resources: &Path) -> AppResult<()> {
    if manager.snapshot_running() {
        return Err("请先停止 Nginx，再更改数据目录。".into());
    }
    if !parent.is_absolute() {
        return Err("请选择数据目录的绝对路径。".into());
    }
    let root = parent.join("LocalDevBridge-data");
    let canonical_parent = parent.canonicalize().map_err(display)?;
    let canonical_source = manager.root().canonicalize().map_err(display)?;
    let canonical_target = canonical_parent.join("LocalDevBridge-data");
    if canonical_target.starts_with(&canonical_source) || canonical_source.starts_with(&canonical_target) {
        return Err("请选择当前数据目录之外的位置。".into());
    }
    copy_data(manager.root(), &root)?;
    let next = Manager::new(root.clone(), resources)?;
    save_root(local, CHOICE_FILE, &root)?;
    *manager = next;
    Ok(())
}

fn saved_root(local: &Path, filename: &str) -> AppResult<Option<PathBuf>> {
    match fs::read(local.join(filename)) {
        Ok(bytes) => {
            let root: PathBuf = serde_json::from_slice(&bytes).map_err(display)?;
            if !root.is_absolute() || !is_owned_root(&root) {
                return Err(format!("找不到已保存的数据目录 {}，请重新连接所在磁盘后重试。", root.display()));
            }
            Ok(Some(root))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(display(error)),
    }
}

fn save_root(local: &Path, filename: &str, root: &Path) -> AppResult<()> {
    fs::create_dir_all(local).map_err(display)?;
    let output = local.join(filename);
    let bytes = serde_json::to_vec(root).map_err(display)?;
    if !fs::read(&output).is_ok_and(|current| current == bytes) {
        atomic_write(&output, &bytes)?;
    }
    Ok(())
}

fn is_owned_root(root: &Path) -> bool {
    fs::symlink_metadata(root).is_ok_and(|metadata| metadata.is_dir() && !platform::is_link(&metadata))
        && fs::symlink_metadata(root.join(OWNED_FILE))
            .is_ok_and(|metadata| metadata.is_file() && !platform::is_link(&metadata))
}

fn copy_data(source: &Path, target: &Path) -> AppResult<()> {
    match fs::symlink_metadata(target) {
        Ok(_) => return Err(format!("{} 已存在，请选择其他位置。", target.display())),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(display(error)),
    }
    let parent = target.parent().ok_or("无法确定数据目录的上级文件夹。")?;
    let scratch = tempfile::tempdir_in(parent).map_err(display)?;
    let staged = scratch.path().join("data");
    fs::create_dir(&staged).map_err(display)?;
    let registry = source.join("projects.json");
    match fs::symlink_metadata(&registry) {
        Ok(metadata) if metadata.is_file() && !platform::is_link(&metadata) => {
            let bytes = fs::read(&registry).map_err(display)?;
            parse_registry(&bytes).map_err(|error| format!("{}：{error}", registry.display()))?;
            fs::write(staged.join("projects.json"), bytes).map_err(display)?;
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(display(error)),
        Ok(_) => return Err(format!("无法复制项目记录 {}。", registry.display())),
    }
    for name in ["sites", "logs"] {
        let path = source.join(name);
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                let output = staged.join(name);
                fs::create_dir(&output).map_err(display)?;
                copy_tree(&path, &output)?;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(display(error)),
        }
    }
    if !staged.join("projects.json").is_file() && has_site_content(&staged.join("sites"))? {
        return Err(format!("项目记录缺失。请恢复 {} 后重试，现有产物已保留。", registry.display()));
    }
    fs::write(staged.join(OWNED_FILE), b"LocalDevBridge").map_err(display)?;
    fs::rename(staged, target).map_err(display)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_site_directories_do_not_block_initialization() {
        let scratch = tempfile::tempdir().unwrap();
        let source = scratch.path().join("legacy");
        let target = scratch.path().join("data");
        fs::create_dir_all(source.join("sites/site-id/version-id")).unwrap();

        assert!(!has_site_content(&source.join("sites")).unwrap());
        assert!(copy_data(&source, &target).is_ok());
        assert!(is_owned_root(&target));
        assert!(!target.join("projects.json").exists());
    }

    #[test]
    fn orphaned_assets_block_copy_without_publishing_a_new_root() {
        let scratch = tempfile::tempdir().unwrap();
        let source = scratch.path().join("legacy");
        let target = scratch.path().join("data");
        let dist = source.join("sites/site-id/version-id");
        fs::create_dir_all(&dist).unwrap();
        fs::write(dist.join("index.html"), b"test").unwrap();

        assert!(copy_data(&source, &target).unwrap_err().contains("项目记录缺失"));
        assert!(!target.exists());
        assert!(dist.join("index.html").is_file());
    }

    #[test]
    fn custom_data_is_copied_and_an_existing_target_is_preserved() {
        let scratch = tempfile::tempdir().unwrap();
        let source = scratch.path().join("legacy");
        let target = scratch.path().join("data");
        let dist = source.join("sites/site-id/version-id");
        fs::create_dir_all(&dist).unwrap();
        fs::write(dist.join("index.html"), b"test").unwrap();
        fs::write(source.join("projects.json"), br#"{"sites":[]}"#).unwrap();

        copy_data(&source, &target).unwrap();
        assert_eq!(fs::read(target.join("sites/site-id/version-id/index.html")).unwrap(), b"test");
        assert!(target.join("projects.json").is_file());
        assert!(copy_data(&source, &target).unwrap_err().contains("已存在"));
        assert!(dist.join("index.html").is_file());
    }

    #[test]
    fn a_different_install_location_copies_the_latest_install_data() {
        let scratch = tempfile::tempdir().unwrap();
        let local = scratch.path().join("appdata");
        let original = scratch.path().join("original");
        let updated = scratch.path().join("updated");
        fs::create_dir(&original).unwrap();
        fs::create_dir(&updated).unwrap();
        let original_root = installation_root(&local, &original).unwrap();
        fs::create_dir(original_root.join("logs")).unwrap();
        fs::write(original_root.join("logs/access.log"), b"latest").unwrap();
        let updated_root = installation_root(&local, &updated).unwrap();

        assert_eq!(updated_root, updated.join("data"));
        assert_eq!(fs::read(updated_root.join("logs/access.log")).unwrap(), b"latest");
        assert!(original_root.join("logs/access.log").is_file());
    }
}
