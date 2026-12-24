use std::fs::{File, OpenOptions, TryLockError};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use velopack::locator::{auto_locate_app_manifest, LocationContext};
use velopack::sources::{GithubSource, NoneSource};
use velopack::{Error, UpdateCheck, UpdateManager, VelopackApp};

const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const RETRY_INTERVAL: Duration = Duration::from_secs(30 * 60);
const REPOSITORY: Option<&str> = option_env!("AUTONEST_UPDATE_REPOSITORY");
const RESTART_FAILED: &str = "تعذّر بدء التحديث. أغلق البرنامج وافتحه مجددًا";

/// Keep a shared lock while the GUI runs so a second launch does not apply
/// an update while an earlier instance is working in the same installation.
pub(crate) fn initialize() -> Option<File> {
    let lock = auto_locate_app_manifest(LocationContext::FromCurrentExe)
        .ok()
        .and_then(|location| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(location.get_root_dir().join("autonest-running.lock"))
                .ok()
        });
    let first_instance = lock.as_ref().is_some_and(|file| file.try_lock().is_ok());
    VelopackApp::build()
        .set_auto_apply_on_startup(first_instance)
        .run();
    let lock = lock?;
    if first_instance {
        lock.unlock().ok()?;
    }
    lock.lock_shared().ok()?;
    Some(lock)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Status {
    #[default]
    Unavailable,
    Checking,
    UpToDate,
    Ready,
    Applying,
    Failed,
}

impl Status {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Unavailable => "التحديثات التلقائية متاحة في النسخة المنشورة على GitHub",
            Self::Checking => "جارٍ البحث عن تحديثات",
            Self::UpToDate => "البرنامج محدّث",
            Self::Ready => "تم تنزيل تحديث. سيُطبّق عند فتح البرنامج مجددًا",
            Self::Applying => "جارٍ تثبيت التحديث",
            Self::Failed => "تعذّر التحديث. ستتم المحاولة تلقائيًا",
        }
    }
}

#[derive(Default)]
pub(crate) struct Updates {
    pub(crate) status: Status,
    pub(crate) restart_error: Option<&'static str>,
    lock: Option<File>,
    messages: Option<Receiver<Status>>,
}

impl Updates {
    pub(crate) fn start(ctx: &egui::Context, lock: Option<File>) -> Self {
        if lock.is_none() {
            return Self::default();
        }

        let (sender, messages) = mpsc::channel();
        let ctx = ctx.clone();
        let worker = thread::Builder::new()
            .name("autonest-updates".into())
            .spawn(move || loop {
                if sender.send(Status::Checking).is_err() {
                    break;
                }
                ctx.request_repaint();
                let status = match check_for_update() {
                    Ok(status) => status,
                    Err(Error::NotInstalled(_)) => Status::Unavailable,
                    Err(_) => Status::Failed,
                };
                if sender.send(status).is_err() {
                    break;
                }
                ctx.request_repaint();
                match status {
                    Status::Ready | Status::Unavailable => break,
                    Status::Failed => thread::sleep(RETRY_INTERVAL),
                    _ => thread::sleep(CHECK_INTERVAL),
                }
            });
        if worker.is_err() {
            return Self {
                status: Status::Failed,
                lock,
                ..Self::default()
            };
        }
        Self {
            status: Status::Checking,
            lock,
            messages: Some(messages),
            ..Self::default()
        }
    }

    pub(crate) fn poll(&mut self) {
        if let Some(status) = self.messages.iter().flat_map(Receiver::try_iter).last() {
            self.status = status;
        }
    }

    pub(crate) fn restart(&mut self) -> bool {
        self.restart_error = self.schedule_restart().err();
        if self.restart_error.is_some() {
            return false;
        }
        self.status = Status::Applying;
        true
    }

    fn schedule_restart(&self) -> Result<(), &'static str> {
        let lock = self.lock.as_ref().ok_or(RESTART_FAILED)?;
        let manager = UpdateManager::new(NoneSource {}, None, None).map_err(|_| RESTART_FAILED)?;
        let package = manager.get_update_pending_restart().ok_or(RESTART_FAILED)?;

        // Upgrade the app's shared lock before handing control to the updater.
        lock.unlock().map_err(|_| RESTART_FAILED)?;
        if let Err(error) = lock.try_lock() {
            let _ = lock.lock_shared();
            return Err(match error {
                TryLockError::WouldBlock => "أغلق نوافذ Auto Nest الأخرى قبل التحديث",
                TryLockError::Error(_) => RESTART_FAILED,
            });
        }

        if manager
            .wait_exit_then_apply_updates(package, false, true, std::iter::empty::<&str>())
            .is_err()
        {
            let _ = lock.unlock();
            let _ = lock.lock_shared();
            return Err(RESTART_FAILED);
        }
        Ok(())
    }
}

fn check_for_update() -> Result<Status, Error> {
    if let Some(repository) = REPOSITORY.filter(|repository| !repository.is_empty()) {
        let source = GithubSource::new(&format!("https://github.com/{repository}"), None, false);
        let manager = UpdateManager::new(source, None, None)?;
        return check_and_download(&manager);
    }
    let manager = UpdateManager::new(NoneSource {}, None, None)?;
    Ok(if manager.get_update_pending_restart().is_some() {
        Status::Ready
    } else {
        Status::Unavailable
    })
}

fn check_and_download(manager: &UpdateManager) -> Result<Status, Error> {
    if manager.get_update_pending_restart().is_some() {
        return Ok(Status::Ready);
    }
    match manager.check_for_updates()? {
        UpdateCheck::UpdateAvailable(update) => {
            manager.download_updates(&update, None)?;
            Ok(Status::Ready)
        }
        UpdateCheck::NoUpdateAvailable => Ok(Status::UpToDate),
        UpdateCheck::RemoteIsEmpty => Ok(Status::Failed),
    }
}
