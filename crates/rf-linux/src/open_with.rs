//! GIO resolves which installed desktop apps can open the selection.
//! Run these calls on a worker because they can access the file and MIME database.

use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone)]
pub struct Application {
    id: String,
    desktop_file: PathBuf,
    pub name: String,
}

impl Application {
    pub fn launch(&self, files: &[PathBuf]) -> Result<()> {
        let status = Command::new("gio").arg("launch").arg(&self.desktop_file).args(files)
            .status().context("could not run gio launch")?;
        if !status.success() {
            bail!("gio launch exited with {status}");
        }
        Ok(())
    }

    pub fn set_default(&self, file: &Path) -> Result<()> {
        gio(Command::new("gio").arg("mime").arg(content_type(file)?).arg(&self.id))?;
        Ok(())
    }
}

fn gio(command: &mut Command) -> Result<String> {
    let output = command.env("LC_ALL", "C").output().context("could not run gio")?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        if error.trim().is_empty() {
            bail!("gio exited with {}", output.status);
        }
        bail!("{}", error.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn content_type(file: &Path) -> Result<String> {
    let info = gio(Command::new("gio").args(["info", "-a", "standard::content-type", "--"]).arg(file))?;
    info.lines()
        .find_map(|line| line.trim().strip_prefix("standard::content-type: "))
        .filter(|value| value.contains('/'))
        .map(str::to_owned)
        .with_context(|| format!("could not determine the type of {}", file.display()))
}

fn handlers(mime: &str) -> Result<(Option<String>, Vec<String>)> {
    let result = gio(Command::new("gio").args(["mime", mime]))?;
    let default = result.lines().find_map(|line| {
        if !line.starts_with("Default application for ") {
            return None;
        }
        line.rsplit_once(": ").map(|(_, id)| id.to_string())
    });
    let mut ids = Vec::new();
    for id in default.iter().map(String::as_str).chain(
        result.lines().filter(|line| line.starts_with('\t')).map(str::trim),
    ) {
        if is_desktop_id(id) && !ids.iter().any(|seen| seen == id) {
            ids.push(id.to_string());
        }
    }
    Ok((default, ids))
}

fn is_desktop_id(id: &str) -> bool {
    id.ends_with(".desktop") && !id.contains(['/', '\\']) && !id.starts_with('.')
}

/// A desktop file ID flattens path separators to hyphens. Prefer a direct hit,
/// and only descend through directory components that can match the ID.
fn find_desktop_file(dir: &Path, id: &str) -> Option<PathBuf> {
    let direct = dir.join(id);
    if direct.is_file() {
        return Some(direct);
    }
    for (index, _) in id.match_indices('-') {
        let part = &id[..index];
        if part.is_empty() || part.starts_with('.') {
            continue;
        }
        let child = dir.join(part);
        if child.is_dir() {
            if let Some(file) = find_desktop_file(&child, &id[index + 1..]) {
                return Some(file);
            }
        }
    }
    None
}

fn application(id: String) -> Option<Application> {
    if !is_desktop_id(&id) {
        return None;
    }
    let system_dirs = std::env::var_os("XDG_DATA_DIRS").filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let desktop_file = dirs::data_dir().into_iter()
        .chain(std::env::split_paths(&system_dirs))
        .filter(|dir| dir.is_absolute())
        .find_map(|dir| find_desktop_file(&dir.join("applications"), &id))?;
    let text = std::fs::read_to_string(&desktop_file).ok()?;
    let entry = text.lines().skip_while(|line| line.trim() != "[Desktop Entry]").skip(1)
        .take_while(|line| !line.trim_start().starts_with('['));
    let name = entry.filter_map(|line| line.trim().strip_prefix("Name="))
        .find(|name| !name.is_empty()).unwrap_or_else(|| id.trim_end_matches(".desktop")).to_string();
    Some(Application { id, desktop_file, name })
}

pub fn default_name(file: &Path) -> Option<String> {
    let id = handlers(&content_type(file).ok()?).ok()?.0?;
    Some(application(id)?.name)
}

pub fn applications_for(files: &[PathBuf]) -> Result<Vec<Application>> {
    let mut by_type = HashMap::new();
    let mut shared: Option<Vec<String>> = None;
    for file in files {
        let mime = content_type(file)?;
        if !by_type.contains_key(&mime) {
            by_type.insert(mime.clone(), handlers(&mime)?.1);
        }
        let ids = &by_type[&mime];
        match &mut shared {
            Some(shared) => shared.retain(|id| ids.contains(id)),
            None => shared = Some(ids.clone()),
        }
    }
    Ok(shared.into_iter().flatten().filter(|id| id != crate::default_fm::DESKTOP_ID)
        .filter_map(application).collect())
}
