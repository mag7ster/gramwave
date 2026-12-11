use gramwave_application::{
    AppError,
    telegram::{AuthRequest, GatewayFuture, MediaPage, TelegramGateway, TelegramUpdate},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;

use super::telegram_mapping::{
    FileReply, MEDIA_FILTERS, search_messages_request, search_page, track,
};

#[path = "telegram_cache.rs"]
mod cache;
pub(crate) use cache::{CacheCategory, CacheFilter, CacheReport, CacheSelection, CacheStats};

struct Pending {
    deadline: Instant,
    reply: oneshot::Sender<Value>,
}
type Registry = Arc<Mutex<HashMap<u64, Pending>>>;
struct Registration {
    deadline: Instant,
    id: u64,
    pending: Registry,
}
impl Drop for Registration {
    fn drop(&mut self) {
        self.pending.lock().unwrap().remove(&self.id);
    }
}
const RESOLVED_MEDIA_LIMIT: usize = 256;
type ResolutionCell =
    Arc<tokio::sync::OnceCell<(Instant, gramwave_application::media::RuntimeMedia)>>;
type Resolutions = Arc<Mutex<HashMap<crate::domain::TrackId, ResolutionCell>>>;

struct MediaResolution<'a> {
    cache: &'a Resolutions,
    id: crate::domain::TrackId,
    cell: ResolutionCell,
}

impl Drop for MediaResolution<'_> {
    fn drop(&mut self) {
        let mut cache = self.cache.lock().unwrap();
        // Waiters share a cell. Invalidation may already have replaced this one.
        if self.cell.get().is_none() {
            if Arc::strong_count(&self.cell) == 2
                && cache
                    .get(&self.id)
                    .is_some_and(|cell| Arc::ptr_eq(cell, &self.cell))
            {
                cache.remove(&self.id);
            }
            return;
        }
        while cache.len() > RESOLVED_MEDIA_LIMIT {
            let oldest = cache
                .iter()
                .filter_map(|(id, cell)| {
                    let active =
                        Arc::strong_count(cell) > 1 + usize::from(Arc::ptr_eq(cell, &self.cell));
                    (!active)
                        .then(|| cell.get().map(|(at, _)| (*id, *at)))
                        .flatten()
                })
                .min_by_key(|(_, at)| *at)
                .map(|(id, _)| id);
            let Some(oldest) = oldest else { break };
            cache.remove(&oldest);
        }
    }
}

pub(crate) type PlaylistHead = Arc<tokio::sync::OnceCell<Value>>;
type PlaylistHeads = Arc<Mutex<HashMap<(i64, String), (Instant, PlaylistHead)>>>;
pub(crate) const PLAYLIST_HEAD_AGE: Duration = Duration::from_secs(300);

#[cfg(feature = "telegram")]
unsafe extern "C" {
    fn td_create_client_id() -> i32;
    fn td_send(client_id: i32, request: *const std::ffi::c_char);
    fn td_receive(timeout: f64) -> *const std::ffi::c_char;
    fn td_execute(request: *const std::ffi::c_char) -> *const std::ffi::c_char;
}

#[derive(Clone)]
pub struct Telegram {
    send: mpsc::Sender<Value>,
    pending: Registry,
    serial: Arc<AtomicU64>,
    stopping: Arc<AtomicBool>,
    worker: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
    downloads: Downloads,
    cache_access: Arc<tokio::sync::RwLock<()>>,
    artwork_cache: Arc<tokio::sync::RwLock<()>>,
    resolved: Resolutions,
    playlist_heads: PlaylistHeads,
    #[cfg(feature = "telegram")]
    system_proxy: Arc<Mutex<Option<super::telegram_connection::system::SystemProxy>>>,
    pub connection: u64,
}
impl Telegram {
    #[cfg(feature = "telegram")]
    pub fn start(
        wake: fastframe_shell::Waker,
    ) -> Result<(Self, mpsc::Receiver<TelegramUpdate>), String> {
        use std::ffi::{CStr, CString};
        static CONNECTION: AtomicU64 = AtomicU64::new(1);
        let connection = CONNECTION.fetch_add(1, Ordering::Relaxed);
        let (send, rx) = mpsc::channel::<Value>();
        let (updates, out) = mpsc::channel();
        let pending = Registry::default();
        let registry = pending.clone();
        let resolved: Resolutions = Default::default();
        let resolved_updates = resolved.clone();
        let downloads = Downloads::default();
        let download_updates = downloads.clone();
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = stopping.clone();
        let system_proxy = Arc::new(Mutex::new(None));
        let active_proxy = system_proxy.clone();
        let worker = std::thread::spawn(move || {
            let id = unsafe {
                td_execute(
                    c"{\"@type\":\"setLogVerbosityLevel\",\"new_verbosity_level\":0}".as_ptr(),
                );
                td_create_client_id()
            };
            let mut closing = None;
            let mut awaiting_qr_confirmation = false;
            loop {
                loop {
                    match rx.try_recv() {
                        Ok(v) => {
                            // Cancelled requests can be dropped before touching TDLib.
                            if v["@extra"]
                                .as_u64()
                                .is_some_and(|key| !registry.lock().unwrap().contains_key(&key))
                            {
                                continue;
                            }
                            if v["@type"] == "logOut" && !awaiting_qr_confirmation {
                                if let Some(pending) = v["@extra"]
                                    .as_u64()
                                    .and_then(|key| registry.lock().unwrap().remove(&key))
                                {
                                    let _ = pending.reply.send(json!({
                                        "@type": "error",
                                        "code": 400,
                                        "message": crate::tr("The QR sign-in attempt is no longer active"),
                                    }));
                                }
                                continue;
                            }
                            if let Ok(s) = CString::new(v.to_string()) {
                                unsafe {
                                    td_send(id, s.as_ptr());
                                }
                            }
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            stop.store(true, Ordering::Release);
                            break;
                        }
                    }
                }
                if stop.load(Ordering::Acquire) && closing.is_none() {
                    unsafe {
                        td_send(id, c"{\"@type\":\"close\"}".as_ptr());
                    }
                    closing = Some(Instant::now());
                }
                let ptr = unsafe { td_receive(0.05) };
                if !ptr.is_null() {
                    let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
                    if let Ok(v) = serde_json::from_str::<Value>(&s) {
                        if v["@client_id"]
                            .as_i64()
                            .is_some_and(|client| client != i64::from(id))
                        {
                            continue;
                        }
                        if v["@type"] == "updateAuthorizationState" {
                            awaiting_qr_confirmation = v["authorization_state"]["@type"]
                                == "authorizationStateWaitOtherDeviceConfirmation";
                        }
                        let update = record_download_state(&download_updates, &v);
                        if let Some(key) = v["@extra"].as_u64() {
                            let mut requests = registry.lock().unwrap();
                            if let Some(pending) = requests.remove(&key) {
                                let _ = pending.reply.send(v);
                            }
                        } else {
                            let closed =
                                v["authorization_state"]["@type"] == "authorizationStateClosed";
                            if let Some(update) =
                                update.or_else(|| super::telegram_mapping::update(v))
                            {
                                match &update {
                                    TelegramUpdate::Message { id, .. } => {
                                        resolved_updates.lock().unwrap().remove(id);
                                    }
                                    TelegramUpdate::Deleted {
                                        chat,
                                        messages,
                                        from_cache: false,
                                    } => {
                                        for message in messages {
                                            resolved_updates.lock().unwrap().remove(
                                                &crate::domain::TrackId {
                                                    chat: *chat,
                                                    message: *message,
                                                },
                                            );
                                        }
                                    }
                                    _ => {}
                                }
                                if updates.send(update).is_ok() {
                                    wake.wake();
                                }
                            }
                            if closed {
                                break;
                            }
                        }
                    }
                }
                registry.lock().unwrap().retain(|_, pending| {
                    !pending.reply.is_closed() && Instant::now() < pending.deadline
                });
                if closing.is_some_and(|t| t.elapsed() >= Duration::from_secs(2)) {
                    break;
                }
            }
            registry.lock().unwrap().clear();
            active_proxy.lock().unwrap().take();
        });
        Ok((
            Self {
                send,
                pending,
                serial: Arc::new(AtomicU64::new(1)),
                stopping,
                worker: Arc::new(Mutex::new(Some(worker))),
                downloads,
                cache_access: Default::default(),
                artwork_cache: Default::default(),
                resolved,
                playlist_heads: Default::default(),
                system_proxy,
                connection,
            },
            out,
        ))
    }
    #[cfg(not(feature = "telegram"))]
    pub fn start(
        _: fastframe_shell::Waker,
    ) -> Result<(Self, mpsc::Receiver<TelegramUpdate>), String> {
        Err("Build with the default telegram feature to connect".into())
    }
    pub(crate) fn close_connection(&self) {
        self.request(json!({"@type": "close"}));
    }

    pub(crate) async fn initialize_connection(
        &self,
        parameters: AuthRequest,
        settings: &super::telegram_connection::ConnectionSettings,
        cancel: &CancellationToken,
    ) -> Result<(), AppError> {
        // TDLib queues this pre-auth request until it initializes ConnectionCreator.
        self.request(json!({"@type": "setNetworkType", "type": {"@type": "networkTypeNone"}}));
        self.authenticate(parameters, cancel).await?;
        self.apply_connection(settings, cancel).await?;
        self.call_async(
            json!({"@type": "setNetworkType", "type": {"@type": "networkTypeOther"}}),
            cancel,
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn apply_connection(
        &self,
        settings: &super::telegram_connection::ConnectionSettings,
        cancel: &CancellationToken,
    ) -> Result<(), AppError> {
        #[cfg(not(feature = "telegram"))]
        {
            let _ = (settings, cancel);
            Err(AppError::Unavailable("Telegram"))
        }
        #[cfg(feature = "telegram")]
        {
            use super::telegram_connection::{Mode, system};
            settings.validate().map_err(AppError::Protocol)?;
            let previous = self
                .call_async(json!({"@type": "getProxies"}), cancel)
                .await?;
            let (bridge, proxy) = match settings.mode {
                Mode::Direct => (None, None),
                Mode::Manual => (None, Some(settings.manual_proxy())),
                Mode::System => {
                    let (bridge, proxy) = system::SystemProxy::start()
                        .await
                        .map_err(|_| AppError::Unavailable("System proxy listener"))?;
                    (Some(bridge), Some(proxy))
                }
            };
            let request = match proxy {
                Some(proxy) => json!({"@type": "addProxy", "proxy": proxy, "enable": true}),
                None => json!({"@type": "disableProxy"}),
            };
            let active = self.call_async(request, cancel).await.map_err(|_| {
                AppError::Protocol(crate::tr("Telegram could not apply the proxy settings."))
            })?;
            *self.system_proxy.lock().unwrap() = bridge;
            if let Some(proxies) = previous["proxies"].as_array() {
                for entry in proxies {
                    if entry["proxy"]["server"] == "127.0.0.1"
                        && entry["proxy"]["type"]["username"] == system::USERNAME
                        && entry["id"] != active["id"]
                    {
                        let _ = self
                            .call_async(
                                json!({"@type": "removeProxy", "proxy_id": entry["id"]}),
                                cancel,
                            )
                            .await;
                    }
                }
            }
            Ok(())
        }
    }

    pub(crate) fn system_proxy_error(&self) -> Option<String> {
        #[cfg(feature = "telegram")]
        if let Some(failure) = self
            .system_proxy
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|proxy| proxy.failure())
        {
            return Some(match failure {
                super::telegram_connection::system::Failure::Resolve => {
                    crate::tr("Could not read the system proxy route for Telegram.")
                }
                super::telegram_connection::system::Failure::Connect => {
                    crate::tr("Could not reach Telegram using the configured system routes.")
                }
            });
        }
        None
    }

    fn request(&self, v: Value) {
        if privacy_safe(&v) && !self.stopping.load(Ordering::Acquire) {
            let _ = self.send.send(v);
        }
    }
    fn register(
        &self,
        mut v: Value,
        timeout: Duration,
    ) -> Result<(Registration, oneshot::Receiver<Value>), AppError> {
        if self.stopping.load(Ordering::Acquire) {
            return Err(AppError::Cancelled);
        }
        if !privacy_safe(&v) {
            return Err(AppError::Telegram {
                code: 403,
                message: "This action is disabled in the read-only player".into(),
            });
        }
        let id = self.serial.fetch_add(1, Ordering::Relaxed);
        v["@extra"] = json!(id);
        let (reply, rx) = oneshot::channel();
        let deadline = Instant::now() + timeout;
        let guard = Registration {
            deadline,
            id,
            pending: self.pending.clone(),
        };
        self.pending
            .lock()
            .unwrap()
            .insert(id, Pending { deadline, reply });
        self.send
            .send(v)
            .map_err(|_| AppError::Unavailable("Telegram"))?;
        Ok((guard, rx))
    }
    pub(super) fn response(v: Value) -> Result<Value, AppError> {
        if v["@type"] == "error" {
            Err(AppError::Telegram {
                code: v["code"].as_i64().unwrap_or(500) as i32,
                message: v["message"].as_str().unwrap_or("Telegram error").into(),
            })
        } else {
            Ok(v)
        }
    }
    pub(super) async fn call_async(
        &self,
        v: Value,
        cancel: &CancellationToken,
    ) -> Result<Value, AppError> {
        self.call_with_timeout(v, cancel, Duration::from_secs(60))
            .await
    }
    async fn call_with_timeout(
        &self,
        v: Value,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> Result<Value, AppError> {
        let (guard, rx) = self.register(v, timeout)?;
        tokio::select! {
            biased;
            _ = cancel.cancelled()=>Err(AppError::Cancelled),
            result=tokio::time::timeout_at(tokio::time::Instant::from_std(guard.deadline),rx)=> {
                let value=result.map_err(|_|AppError::Timeout("Telegram RPC"))?.map_err(|_|if Instant::now()>=guard.deadline {AppError::Timeout("Telegram RPC")}else{AppError::Unavailable("Telegram")})?;
                Self::response(value)
            }
        }
    }
    pub fn shutdown(&self, timeout: Duration) -> Result<(), String> {
        self.stopping.store(true, Ordering::Release);
        for (_, pending) in self.pending.lock().unwrap().drain() {
            let _ = pending.deadline;
            drop(pending.reply);
        }
        let deadline = Instant::now() + timeout;
        let mut worker = self.worker.lock().map_err(|e| e.to_string())?;
        if let Some(handle) = worker.as_ref() {
            while !handle.is_finished() {
                if Instant::now() >= deadline {
                    return Err("Telegram shutdown timed out".into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if let Some(handle) = worker.take() {
            handle
                .join()
                .map_err(|_| "Telegram worker panicked".to_owned())?;
        }
        Ok(())
    }
    pub(crate) async fn chat_url(
        &self,
        chat: i64,
        cancel: &CancellationToken,
    ) -> Result<String, AppError> {
        let chat = self
            .call_async(json!({"@type":"getChat","chat_id":chat}), cancel)
            .await?;
        let ty = &chat["type"];
        let peer = match ty["@type"].as_str() {
            Some("chatTypeSupergroup") => {
                self.call_async(
                    json!({"@type":"getSupergroup","supergroup_id":ty["supergroup_id"]}),
                    cancel,
                )
                .await?
            }
            Some("chatTypePrivate") => {
                self.call_async(json!({"@type":"getUser","user_id":ty["user_id"]}), cancel)
                    .await?
            }
            _ => return Ok(String::new()),
        };
        Ok(peer["usernames"]["active_usernames"][0]
            .as_str()
            .map(|s| format!("https://t.me/{s}"))
            .unwrap_or_default())
    }
    pub(crate) fn ready_playlist_head(&self, chat: i64, filter: &str) -> Option<Value> {
        let heads = self.playlist_heads.lock().unwrap();
        let (started, cell) = heads.get(&(chat, filter.to_owned()))?;
        (started.elapsed() < PLAYLIST_HEAD_AGE)
            .then(|| cell.get().cloned())
            .flatten()
    }

    pub(crate) fn reserve_playlist_head(&self, chat: i64, filter: &str) -> PlaylistHead {
        let key = (chat, filter.to_owned());
        let mut heads = self.playlist_heads.lock().unwrap();
        heads.retain(|_, (started, _)| started.elapsed() < PLAYLIST_HEAD_AGE);
        if heads.len() >= 48
            && !heads.contains_key(&key)
            && let Some(oldest) = heads
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(key, _)| key.clone())
        {
            heads.remove(&oldest);
        }
        heads
            .entry(key)
            .or_insert_with(|| (Instant::now(), Default::default()))
            .1
            .clone()
    }

    pub(crate) async fn request_reserved_head(
        &self,
        request: Value,
        cell: &PlaylistHead,
        cancel: &CancellationToken,
    ) -> Result<Value, AppError> {
        tokio::select! {
            _ = cancel.cancelled() => Err(AppError::Cancelled),
            result = cell.get_or_try_init(|| self.call_async(request, cancel)) => result.cloned(),
        }
    }

    pub(crate) async fn playlist_head(
        &self,
        request: Value,
        cancel: &CancellationToken,
    ) -> Result<Value, AppError> {
        let key = (
            request["chat_id"].as_i64().unwrap_or_default(),
            request["filter"]["@type"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        );
        let cached = self.playlist_heads.lock().unwrap().remove(&key);
        if let Some((_, cell)) = cached.filter(|(started, _)| started.elapsed() < PLAYLIST_HEAD_AGE)
        {
            self.request_reserved_head(request, &cell, cancel).await
        } else {
            self.call_async(request, cancel).await
        }
    }

    pub(crate) async fn artwork(
        &self,
        file: i64,
        cancel: &CancellationToken,
    ) -> Result<String, AppError> {
        self.cached_artwork(file, cancel)
            .await
            .map(|(path, _)| path)
    }
    pub(super) async fn get_file(
        &self,
        id: i64,
        cancel: &CancellationToken,
    ) -> Result<FileReply, AppError> {
        let file = self
            .call_file(json!({"@type":"getFile","file_id":id}), cancel)
            .await?;
        if file.id != id {
            return Err(AppError::Protocol(
                "Unexpected downloaded file identity".into(),
            ));
        }
        Ok(file)
    }

    pub(super) async fn call_file(
        &self,
        request: Value,
        cancel: &CancellationToken,
    ) -> Result<FileReply, AppError> {
        let value = self.call_async(request, cancel).await?;
        if value["@type"] != "file" {
            return Err(AppError::Protocol("Invalid Telegram file reply".into()));
        }
        FileReply::decode(&value)
    }

    pub(crate) async fn cached_artwork(
        &self,
        file: i64,
        cancel: &CancellationToken,
    ) -> Result<(String, tokio::sync::OwnedRwLockReadGuard<()>), AppError> {
        let cache = self.artwork_cache_read(cancel).await?;
        let mut pending = CancelCacheDownload {
            telegram: self,
            file: Some(file),
        };
        let file = self
            .call_file(
                json!({"@type":"downloadFile","file_id":file,"priority":1,"offset":0,"limit":0,"synchronous":true}),
                cancel,
            )
            .await?
            .into_file();
        pending.file = None;
        if file.complete {
            file.path
                .map(|path| (path, cache))
                .ok_or(AppError::Unavailable("Artwork"))
        } else {
            Err(AppError::Unavailable("Artwork"))
        }
    }
    pub(crate) async fn begin_download(
        &self,
        file: i64,
        offset: u64,
        full: bool,
        cancel: &CancellationToken,
    ) -> Result<DownloadLease, AppError> {
        let request = DownloadRange {
            priority: if full { 8 } else { 32 },
            offset,
            limit: 0,
        };
        self.begin_range(file, request, cancel).await
    }

    pub(super) async fn begin_stream_download(
        &self,
        file: i64,
        offset: u64,
        limit: u64,
        cancel: &CancellationToken,
    ) -> Result<DownloadLease, AppError> {
        let request = DownloadRange {
            priority: if limit == 0 { 32 } else { 4 },
            offset,
            limit,
        };
        self.begin_range(file, request, cancel).await
    }

    async fn begin_range(
        &self,
        file: i64,
        range: DownloadRange,
        cancel: &CancellationToken,
    ) -> Result<DownloadLease, AppError> {
        let cache = self.cache_read(cancel).await?;
        let (gate, state) = {
            let mut downloads = self.downloads.lock().unwrap();
            let entry = downloads.entry(file).or_default();
            *entry.ranges.entry(range).or_default() += 1;
            (entry.gate.clone(), entry.state.subscribe())
        };
        let lease = DownloadLease {
            _cache: cache,
            tg: self.clone(),
            file,
            range,
            state,
        };
        let _gate = tokio::select! {_=cancel.cancelled()=>return Err(AppError::Cancelled),lock=gate.lock()=>lock};
        let request = {
            let downloads = self.downloads.lock().unwrap();
            let entry = &downloads[&file];
            let highest = *entry.ranges.last_key_value().unwrap().0;
            let desired = if range.priority == highest.priority {
                range
            } else {
                entry.desired(highest)
            };
            (entry.active != Some(desired)).then_some(desired)
        };
        if let Some(range) = request {
            self.call_async(range.request(file), cancel).await?;
            if let Some(entry) = self.downloads.lock().unwrap().get_mut(&file) {
                entry.active = Some(range);
            }
        }
        Ok(lease)
    }
    pub(crate) fn configure_cache(&self) {
        self.request(json!({"@type":"setOption","name":"use_storage_optimizer","value":{"@type":"optionValueBoolean","value":false}}));
    }
    pub(crate) async fn message_link(
        &self,
        chat: i64,
        message: i64,
        cancel: &CancellationToken,
    ) -> Result<String, AppError> {
        let value=self.call_async(json!({"@type":"getMessageLink","chat_id":chat,"message_id":message,"media_timestamp":0,"for_album":false,"in_message_thread":false}),cancel).await?;
        value["link"]
            .as_str()
            .map(str::to_owned)
            .ok_or(AppError::Unavailable("Message link"))
    }
    pub fn offline(&self) {
        self.request(json!({"@type":"setOption","name":"online","value":{"@type":"optionValueBoolean","value":false}}));
    }
}
type Downloads = Arc<Mutex<HashMap<i64, DownloadEntry>>>;

struct CancelCacheDownload<'a> {
    telegram: &'a Telegram,
    file: Option<i64>,
}
impl Drop for CancelCacheDownload<'_> {
    fn drop(&mut self) {
        if let Some(file) = self.file {
            let downloads = self.telegram.downloads.lock().unwrap();
            if !downloads.contains_key(&file) {
                self.telegram.request(json!({
                    "@type":"cancelDownloadFile","file_id":file,"only_if_pending":false
                }));
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DownloadState {
    pub path: Option<String>,
    pub active: bool,
    pub complete: bool,
    pub offset: u64,
    pub available_until: u64,
}

#[cfg(any(feature = "telegram", test))]
fn record_download_state(downloads: &Downloads, value: &Value) -> Option<TelegramUpdate> {
    let update = value["@type"] == "updateFile";
    let file = if update {
        &value["file"]
    } else if value["@type"] == "file" {
        value
    } else {
        return None;
    };
    let file = FileReply::decode(file).ok()?;
    let local = file.local.as_ref()?;
    let downloads = downloads.lock().unwrap();
    if let Some(entry) = downloads.get(&file.id) {
        let state = DownloadState {
            path: Some(&local.path).filter(|path| !path.is_empty()).cloned(),
            active: local.is_downloading_active,
            complete: local.is_downloading_completed,
            offset: local.download_offset,
            available_until: local
                .download_offset
                .saturating_add(local.downloaded_prefix_size),
        };
        entry.state.send_if_modified(|current| {
            if *current == state {
                return false;
            }
            *current = state;
            true
        });
    }
    update.then(|| TelegramUpdate::File(file.into_file()))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct DownloadRange {
    priority: u8,
    offset: u64,
    limit: u64,
}
impl DownloadRange {
    fn request(self, file: i64) -> Value {
        json!({"@type":"downloadFile","file_id":file,"priority":self.priority,"offset":self.offset,"limit":self.limit,"synchronous":false})
    }
}
#[derive(Default)]
struct DownloadEntry {
    ranges: std::collections::BTreeMap<DownloadRange, usize>,
    active: Option<DownloadRange>,
    gate: Arc<tokio::sync::Mutex<()>>,
    state: watch::Sender<DownloadState>,
}
impl DownloadEntry {
    fn desired(&self, highest: DownloadRange) -> DownloadRange {
        self.active
            .filter(|range| range.priority == highest.priority && self.ranges.contains_key(range))
            .unwrap_or(highest)
    }
}
pub(crate) struct DownloadLease {
    _cache: tokio::sync::OwnedRwLockReadGuard<()>,
    tg: Telegram,
    file: i64,
    range: DownloadRange,
    pub(super) state: watch::Receiver<DownloadState>,
}
impl Drop for DownloadLease {
    fn drop(&mut self) {
        let mut downloads = self.tg.downloads.lock().unwrap();
        let Some(entry) = downloads.get_mut(&self.file) else {
            return;
        };
        let count = entry.ranges.get_mut(&self.range).unwrap();
        *count -= 1;
        if *count == 0 {
            entry.ranges.remove(&self.range);
        }
        if let Some((&highest, _)) = entry.ranges.last_key_value() {
            let desired = entry.desired(highest);
            if entry.active.is_some() && entry.active != Some(desired) {
                entry.active = Some(desired);
                self.tg.request(desired.request(self.file));
            }
        } else {
            downloads.remove(&self.file);
            self.tg.request(
                json!({"@type":"cancelDownloadFile","file_id":self.file,"only_if_pending":false}),
            );
        }
    }
}

fn privacy_safe(v: &Value) -> bool {
    let method = v["@type"].as_str().unwrap_or("");
    matches!(
        method,
        "getChat"
            | "getChats"
            | "loadChats"
            | "getMessage"
            | "getMessageLocally"
            | "getRemoteFile"
            | "deleteFile"
            | "getMessages"
            | "getChatHistory"
            | "getChatSparseMessagePositions"
            | "searchChatMessages"
            | "searchChats"
            | "searchPublicChats"
            | "searchChatsOnServer"
            | "getFile"
            | "getCustomEmojiStickers"
            | "getFileDownloadedPrefixSize"
            | "downloadFile"
            | "cancelDownloadFile"
            | "getMessageLink"
            | "getSupergroup"
            | "getUser"
            | "getOption"
            | "getStorageStatistics"
            | "optimizeStorage"
            | "close"
            | "logOut"
            | "setLogVerbosityLevel"
            | "setTdlibParameters"
            | "getProxies"
            | "addProxy"
            | "disableProxy"
            | "removeProxy"
            | "requestQrCodeAuthentication"
            | "checkAuthenticationCode"
            | "checkAuthenticationPassword"
            | "checkAuthenticationEmailCode"
            | "setAuthenticationEmailAddress"
            | "setAuthenticationPhoneNumber"
            | "resendAuthenticationCode"
    ) || (method == "setNetworkType"
        && matches!(
            v["type"]["@type"].as_str(),
            Some("networkTypeNone" | "networkTypeOther")
        ))
        || (method == "setOption" && matches!(v["name"].as_str(), Some("use_storage_optimizer")))
        || (method == "setOption" && v["name"] == "online" && v["value"]["value"] == false)
}

#[cfg(test)]
impl Telegram {
    pub fn mock_rpc(mut handler: impl FnMut(Value) -> Value + Send + 'static) -> Self {
        let (send, rx) = mpsc::channel::<Value>();
        let pending = Registry::default();
        let registry = pending.clone();
        let downloads = Downloads::default();
        let download_updates = downloads.clone();
        std::thread::spawn(move || {
            while let Ok(v) = rx.recv() {
                let id = v["@extra"].as_u64();
                let response = handler(v);
                record_download_state(&download_updates, &response);
                if let Some(pending) = id.and_then(|id| registry.lock().unwrap().remove(&id)) {
                    let _ = pending.reply.send(response);
                }
            }
        });
        Self {
            send,
            pending,
            serial: Arc::new(AtomicU64::new(1)),
            stopping: Default::default(),
            worker: Default::default(),
            connection: 1,
            downloads,
            cache_access: Default::default(),
            artwork_cache: Default::default(),
            resolved: Default::default(),
            playlist_heads: Default::default(),
            #[cfg(feature = "telegram")]
            system_proxy: Default::default(),
        }
    }

    pub(super) fn mock_file_update(&self, file: Value) {
        record_download_state(&self.downloads, &json!({"@type":"updateFile","file":file}));
    }
    #[cfg(feature = "native-tests")]
    pub fn mock_file(path: std::path::PathBuf) -> Self {
        Self::mock_rpc(move |v| {
            let size = std::fs::metadata(&path).unwrap().len();
            match v["@type"].as_str().unwrap_or("") {
                "getFileDownloadedPrefixSize" => {
                    json!({"size":size.saturating_sub(v["offset"].as_u64().unwrap_or(0))})
                }
                _ => {
                    json!({"@type":"file","id":v["file_id"],"size":size,"local":{"path":path,"is_downloading_completed":true}})
                }
            }
        })
    }
}
#[cfg(test)]
#[path = "telegram/tests.rs"]
mod tests;

impl TelegramGateway for Telegram {
    fn search_media<'a>(
        &'a self,
        chat: i64,
        kind: crate::domain::MediaKind,
        cursor: i64,
        offset: i32,
        cancel: &'a CancellationToken,
    ) -> GatewayFuture<'a, MediaPage> {
        Box::pin(async move {
            let filter = MEDIA_FILTERS[usize::from(kind)];
            let value = self
                .call_async(
                    search_messages_request(chat, filter, cursor, offset),
                    cancel,
                )
                .await?;
            let (messages, next, newest) = search_page(&value, cursor, offset)?;
            Ok(MediaPage {
                newest,
                tracks: messages.iter().filter_map(|m| track(chat, m)).collect(),
                next,
            })
        })
    }
    fn message<'a>(
        &'a self,
        id: crate::domain::TrackId,
        cancel: &'a CancellationToken,
    ) -> GatewayFuture<'a, gramwave_application::media::RuntimeMedia> {
        Box::pin(async move {
            let cell = self.resolved.lock().unwrap().entry(id).or_default().clone();
            let resolution = MediaResolution {
                cache: &self.resolved,
                id,
                cell,
            };
            resolution
                .cell
                .get_or_try_init(|| async {
                    let value = self
                        .call_async(
                            json!({"@type":"getMessage","chat_id":id.chat,"message_id":id.message}),
                            cancel,
                        )
                        .await?;
                    super::telegram_mapping::track(id.chat, &value)
                        .filter(|t| t.id() == id && t.file > 0)
                        .map(|track| (Instant::now(), track.runtime()))
                        .ok_or(AppError::Telegram {
                            code: 404,
                            message: crate::tr("This message no longer contains playable audio"),
                        })
                })
                .await
                .map(|(_, media)| media.clone())
        })
    }

    fn file<'a>(
        &'a self,
        id: i64,
        cancel: &'a CancellationToken,
    ) -> GatewayFuture<'a, gramwave_application::telegram::TelegramFile> {
        Box::pin(async move { Ok(self.get_file(id, cancel).await?.into_file()) })
    }
    fn authenticate<'a>(
        &'a self,
        request: AuthRequest,
        cancel: &'a CancellationToken,
    ) -> GatewayFuture<'a, ()> {
        Box::pin(async move {
            let value = match request {
                AuthRequest::Qr => {
                    json!({"@type":"requestQrCodeAuthentication","other_user_ids":[]})
                }
                AuthRequest::CancelQr => json!({"@type":"logOut"}),
                AuthRequest::Phone(phone) => {
                    json!({"@type":"setAuthenticationPhoneNumber","phone_number":phone,"settings":null})
                }
                AuthRequest::Code(code) => json!({"@type":"checkAuthenticationCode","code":code}),
                AuthRequest::EmailCode(code) => {
                    json!({"@type":"checkAuthenticationEmailCode","code":{"@type":"emailAddressAuthenticationCode","code":code}})
                }
                AuthRequest::Password(password) => {
                    json!({"@type":"checkAuthenticationPassword","password":password})
                }
                AuthRequest::Email(email) => {
                    json!({"@type":"setAuthenticationEmailAddress","email_address":email})
                }
                AuthRequest::Resend => json!({"@type":"resendAuthenticationCode","reason":null}),
                AuthRequest::Close => json!({"@type":"close"}),
                AuthRequest::Parameters(p) => {
                    let system = match std::env::consts::OS {
                        "linux" => "Linux",
                        "macos" => "macOS",
                        "windows" => "Windows",
                        other => other,
                    };
                    json!({"@type":"setTdlibParameters","database_directory":p.database,"files_directory":p.files,"use_message_database":true,"use_file_database":true,"use_chat_info_database":true,"use_secret_chats":false,"api_id":p.api_id,"api_hash":p.api_hash,"system_language_code":"en","device_model":"Gramwave","system_version":system,"application_version":env!("CARGO_PKG_VERSION")})
                }
            };
            self.call_async(value, cancel).await.map(|_| ())
        })
    }
}

#[cfg(all(test, feature = "telegram"))]
#[test]
fn linked_tdlib_reports_expected_version() {
    use std::ffi::CStr;

    // TDLib owns the result and keeps it valid until the next call on this thread.
    let response = unsafe {
        let response = td_execute(c"{\"@type\":\"getOption\",\"name\":\"version\"}".as_ptr());
        assert!(!response.is_null());
        CStr::from_ptr(response)
    };
    let version: serde_json::Value = serde_json::from_slice(response.to_bytes()).unwrap();
    assert_eq!(version["value"], "1.8.61");
    assert!(unsafe { td_create_client_id() } > 0);
}
