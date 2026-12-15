use anyhow::{Context, Result, bail, ensure};
use rustyfiles_dialog::proto::{Filter, Mode, PortalChoice, PortalReply, PortalRequest, Request};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{Semaphore, oneshot};
use url::Url;
use zbus::message::Header;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const SERVICE: &str = "org.freedesktop.impl.portal.desktop.rustyfiles";
const DESKTOP: &str = "/org/freedesktop/portal/desktop";
const FRONTEND: &str = "org.freedesktop.portal.Desktop";

type Options = HashMap<String, OwnedValue>;
type FilterSpec = (String, Vec<(u32, String)>);
type Answer = (u32, Options);

pub async fn serve() -> Result<()> {
    let sibling = std::env::current_exe()?.with_file_name("rustyfiles");
    let picker = std::env::var_os("RUSTYFILES_PORTAL_PICKER").map(PathBuf::from).unwrap_or(sibling);
    ensure!(picker.is_absolute(), "picker executable must have an absolute path");
    let _connection = zbus::connection::Builder::session()?
        .name(SERVICE)?
        .serve_at(DESKTOP, FileChooser { picker, slots: Semaphore::new(8) })?
        .build().await?;
    std::future::pending::<()>().await;
    Ok(())
}

struct FileChooser {
    picker: PathBuf,
    slots: Semaphore,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooser {
    #[zbus(property)]
    fn version(&self) -> u32 { 4 }

    #[zbus(out_args("response", "results"))]
    async fn open_file(&self, handle: OwnedObjectPath, app_id: String, parent_window: String, title: String,
        options: Options, #[zbus(connection)] conn: &zbus::Connection, #[zbus(header)] header: Header<'_>,
    ) -> zbus::fdo::Result<Answer> {
        let mode = if option::<bool>(&options, "directory").unwrap_or(false) { Mode::Folder } else { Mode::Open };
        self.choose(conn, header, handle, Selection::new(mode, app_id, parent_window, title, options, None)).await
    }

    #[zbus(out_args("response", "results"))]
    async fn save_file(&self, handle: OwnedObjectPath, app_id: String, parent_window: String, title: String,
        options: Options, #[zbus(connection)] conn: &zbus::Connection, #[zbus(header)] header: Header<'_>,
    ) -> zbus::fdo::Result<Answer> {
        self.choose(conn, header, handle, Selection::new(Mode::Save, app_id, parent_window, title, options, None)).await
    }

    #[zbus(out_args("response", "results"))]
    async fn save_files(&self, handle: OwnedObjectPath, app_id: String, parent_window: String, title: String,
        options: Options, #[zbus(connection)] conn: &zbus::Connection, #[zbus(header)] header: Header<'_>,
    ) -> zbus::fdo::Result<Answer> {
        let names = option::<Vec<Vec<u8>>>(&options, "files").unwrap_or_default();
        self.choose(conn, header, handle, Selection::new(Mode::Folder, app_id, parent_window, title, options, Some(names))).await
    }
}

struct Pending {
    sender: String,
    close: Mutex<Option<oneshot::Sender<()>>>,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl Pending {
    async fn close(&self, #[zbus(header)] header: Header<'_>) -> zbus::fdo::Result<()> {
        if header.sender().map(|name| name.as_str()) != Some(self.sender.as_str()) {
            return Err(zbus::fdo::Error::AccessDenied("request belongs to another client".into()));
        }
        if let Some(sender) = self.close.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = sender.send(());
        }
        Ok(())
    }
}

impl FileChooser {
    async fn choose(&self, conn: &zbus::Connection, header: Header<'_>, handle: OwnedObjectPath, selection: Result<Selection>) -> zbus::fdo::Result<Answer> {
        let owner = zbus::fdo::DBusProxy::new(conn).await?.get_name_owner(FRONTEND.try_into().map_err(|e: zbus::names::Error| zbus::fdo::Error::Failed(e.to_string()))?).await?;
        let sender = header.sender().filter(|name| name.as_str() == owner.as_str())
            .ok_or_else(|| zbus::fdo::Error::AccessDenied("FileChooser is called by XDG Desktop Portal".into()))?;
        if !handle.as_str().starts_with("/org/freedesktop/portal/desktop/request/") {
            return Err(zbus::fdo::Error::InvalidArgs("invalid request handle".into()));
        }
        let Ok(_slot) = self.slots.try_acquire() else { return Ok((2, Options::new())) };
        let selection = selection.map_err(|error| zbus::fdo::Error::InvalidArgs(error.to_string()))?;
        let (tx, mut closed) = oneshot::channel();
        let pending = Pending { sender: sender.as_str().to_owned(), close: Mutex::new(Some(tx)) };
        if !conn.object_server().at(handle.clone(), pending).await? {
            return Err(zbus::fdo::Error::InvalidArgs("request is already open".into()));
        }

        let answer = tokio::select! {
            biased;
            _ = &mut closed => (1, Options::new()),
            result = self.pick(&selection) => match result.and_then(|reply| selection.answer(reply)) {
                Ok(answer) => answer,
                Err(error) => {
                    log::warn!("file chooser: {error:#}");
                    (2, Options::new())
                }
            }
        };
        conn.object_server().remove::<Pending, _>(handle).await?;
        Ok(answer)
    }

    async fn pick(&self, selection: &Selection) -> Result<PortalReply> {
        let mut child = Command::new(&self.picker).args(["--pick", "-"])
            .env("RUSTYFILES_PORTAL_PARENT", &selection.parent)
            .env("RUSTYFILES_PORTAL_MODAL", if selection.modal { "1" } else { "0" })
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit())
            .kill_on_drop(true).spawn().context("start RustyFiles picker")?;
        let mut input = child.stdin.take().context("open picker input")?;
        let request = serde_json::to_vec(&selection.request)?;
        ensure!(request.len() <= 1 << 20, "picker request is too large");
        input.write_all(&(request.len() as u32).to_le_bytes()).await?;
        input.write_all(&request).await?;
        input.shutdown().await?;
        drop(input);

        let mut output = child.stdout.take().context("open picker output")?;
        let mut header = [0; 4];
        output.read_exact(&mut header).await.context("read picker response header")?;
        let size = u32::from_le_bytes(header) as usize;
        ensure!(size <= 16 << 20, "picker response is too large");
        let mut body = vec![0; size];
        output.read_exact(&mut body).await.context("read picker response")?;
        ensure!(child.wait().await?.success(), "picker exited unsuccessfully");
        Ok(serde_json::from_slice(&body)?)
    }
}

struct Selection {
    request: PortalRequest,
    parent: String,
    modal: bool,
    filters: Vec<FilterSpec>,
    files: Option<Vec<OsString>>,
}

impl Selection {
    fn new(mode: Mode, app_id: String, parent: String, title: String, options: Options, files: Option<Vec<Vec<u8>>>) -> Result<Self> {
        let initial_file = option::<Vec<u8>>(&options, "current_file").and_then(absolute_path);
        let folder = option::<Vec<u8>>(&options, "current_folder").and_then(absolute_path)
            .or_else(|| initial_file.as_ref()?.parent().map(Path::to_path_buf));
        let file_name = option::<String>(&options, "current_name").or_else(|| {
            Some(initial_file.as_ref()?.file_name()?.to_string_lossy().into_owned())
        }).unwrap_or_default();
        let mut filters = option::<Vec<FilterSpec>>(&options, "filters").unwrap_or_default();
        let current = option::<FilterSpec>(&options, "current_filter");
        if filters.is_empty() {
            filters.extend(current.clone());
        }
        let filter_index = current.and_then(|selected| filters.iter().position(|filter| *filter == selected)).map_or(1, |i| i as u32 + 1);
        let patterns = mime_patterns(&filters);
        let choices = option::<Vec<PortalChoice>>(&options, "choices").unwrap_or_default().into_iter().map(|mut choice| {
            if choice.2.is_empty() && choice.3 != "true" {
                choice.3 = "false".into();
            } else if !choice.2.is_empty() && !choice.2.iter().any(|(id, _)| *id == choice.3) {
                choice.3 = choice.2[0].0.clone();
            }
            choice
        }).collect();
        let files = files.map(|files| {
            ensure!(!files.is_empty() && files.len() <= 1024, "invalid SaveFiles filename count");
            files.into_iter().map(|bytes| {
                let name = nul_string(bytes).context("invalid filename")?;
                let mut components = Path::new(&name).components();
                ensure!(matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
                    && !name.as_bytes().contains(&b'/'), "SaveFiles expects basenames");
                Ok(name)
            }).collect::<Result<Vec<_>>>()
        }).transpose()?;
        let request = Request {
            mode,
            multi: mode == Mode::Open && option::<bool>(&options, "multiple").unwrap_or(false),
            title,
            ok_label: option(&options, "accept_label").unwrap_or_default(),
            file_name,
            filters: patterns,
            filter_index,
            overwrite_prompt: mode == Mode::Save,
            app: app_id,
            folder_from_app: Some(folder.is_some()),
            ..Default::default()
        };
        Ok(Self {
            request: PortalRequest { request, folder: folder.map(|p| p.into_os_string().into_vec()), choices },
            parent,
            modal: option::<bool>(&options, "modal").unwrap_or(true),
            filters, files,
        })
    }

    fn answer(self, reply: PortalReply) -> Result<Answer> {
        if !reply.accepted {
            return Ok((1, Options::new()));
        }
        let mut paths: Vec<_> = reply.paths.into_iter().map(|bytes| absolute_path(bytes).context("invalid returned path"))
            .collect::<Result<_>>()?;
        ensure!(!paths.is_empty(), "picker accepted an empty selection");
        if !self.request.request.multi {
            ensure!(paths.len() == 1, "picker returned too many paths");
        }
        match self.request.request.mode {
            Mode::Open => ensure!(paths.iter().all(|path| path.is_file()), "selected file is missing"),
            Mode::Folder => ensure!(paths.iter().all(|path| path.is_dir()), "selected folder is missing"),
            Mode::Save => ensure!(paths[0].parent().is_some_and(Path::is_dir) && !paths[0].is_dir(), "invalid save location"),
        }
        if let Some(files) = self.files {
            paths = unique_paths(&paths[0], files)?;
        }
        let uris: Vec<String> = paths.iter().map(|path| {
            Url::from_file_path(path).map(String::from).map_err(|()| anyhow::anyhow!("invalid file URI"))
        }).collect::<Result<_>>()?;
        let mut out = Options::new();
        insert(&mut out, "uris", uris)?;
        if !reply.choices.is_empty() {
            insert(&mut out, "choices", reply.choices)?;
        }
        if let Some(filter) = reply.filter_index.checked_sub(1).and_then(|i| self.filters.get(i as usize)) {
            insert(&mut out, "current_filter", filter.clone())?;
        }
        Ok((0, out))
    }
}

fn option<T: TryFrom<OwnedValue>>(options: &Options, name: &str) -> Option<T> {
    T::try_from(options.get(name)?.try_clone().ok()?).ok()
}

fn insert<'a>(options: &mut Options, key: &str, value: impl Into<Value<'a>>) -> Result<()> {
    options.insert(key.into(), OwnedValue::try_from(value.into())?);
    Ok(())
}

fn nul_string(mut bytes: Vec<u8>) -> Option<OsString> {
    if bytes.last() == Some(&0) {
        bytes.pop();
    }
    (!bytes.is_empty() && !bytes.contains(&0)).then(|| OsString::from_vec(bytes))
}

fn absolute_path(bytes: Vec<u8>) -> Option<PathBuf> {
    let path = PathBuf::from(nul_string(bytes)?);
    path.is_absolute().then_some(path)
}

fn unique_paths(dir: &Path, files: Vec<OsString>) -> Result<Vec<PathBuf>> {
    let mut used = HashSet::new();
    files.into_iter().map(|file| {
        let path = Path::new(&file);
        let stem = path.file_stem().context("filename has no stem")?;
        for index in 0..10_000 {
            let candidate = if index == 0 { dir.join(&file) } else {
                let mut name = stem.to_os_string();
                name.push(format!(" ({index})"));
                if let Some(extension) = path.extension() {
                    name.push(".");
                    name.push(extension);
                }
                dir.join(name)
            };
            if used.contains(&candidate) {
                continue;
            }
            match std::fs::symlink_metadata(&candidate) {
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    used.insert(candidate.clone());
                    return Ok(candidate);
                }
                Err(error) => return Err(error.into()),
            }
        }
        bail!("could not choose a unique name for {}", path.display())
    }).collect()
}

fn mime_patterns(filters: &[FilterSpec]) -> Vec<Filter> {
    let glob_db = filters.iter().any(|(_, rules)| rules.iter().any(|(kind, _)| *kind == 1))
        .then(|| std::fs::read_to_string("/usr/share/mime/globs2").unwrap_or_default());
    filters.iter().map(|(name, rules)| {
        let mut patterns = Vec::new();
        for (kind, value) in rules {
            if *kind == 0 {
                if !value.contains(';') { patterns.push(value.clone()); }
            } else if *kind == 1 {
                let prefix = value.strip_suffix('*');
                for line in glob_db.as_deref().unwrap_or_default().lines() {
                    let mut fields = line.split(':');
                    let (Some(weight), Some(mime), Some(glob)) = (fields.next(), fields.next(), fields.next()) else { continue };
                    if weight.parse::<u16>().is_ok() && (mime == value || prefix.is_some_and(|p| mime.starts_with(p)))
                        && !glob.contains([';', '[', ']']) && !patterns.iter().any(|old| old == glob) {
                        patterns.push(glob.to_owned());
                    }
                }
            }
        }
        Filter { name: name.clone(), spec: patterns.join(";") }
    }).collect()
}
