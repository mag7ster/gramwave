use crate::{
    error::AppError,
    media::{MediaPlaylist, MediaTrack, RuntimeMedia},
};
use gramwave_domain::{MediaKind, TrackId};
use std::{future::Future, pin::Pin};
use tokio_util::sync::CancellationToken;
pub type GatewayFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, AppError>> + Send + 'a>>;
#[derive(Clone, Debug, Default, PartialEq)]
pub enum AuthorizationState {
    #[default]
    Starting,
    Parameters,
    Phone,
    Confirmation(String),
    Code {
        email: bool,
        delivery: String,
        next: bool,
        timeout: u64,
    },
    Password(String),
    Email,
    Ready,
    Closing,
    Closed,
}
#[derive(Clone, Debug)]
pub struct TelegramParameters {
    pub api_id: i32,
    pub api_hash: String,
    pub database: String,
    pub files: String,
}
#[derive(Clone, Debug)]
pub enum AuthRequest {
    Qr,
    CancelQr,
    Phone(String),
    Code(String),
    EmailCode(String),
    Password(String),
    Email(String),
    Resend,
    Parameters(TelegramParameters),
    Close,
}
#[derive(Clone, Debug, Default)]
pub struct TelegramFile {
    pub id: i64,
    pub size: u64,
    pub downloaded: u64,
    pub path: Option<String>,
    pub complete: bool,
}
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PersonalChatList {
    Main,
    Archive,
}
impl PersonalChatList {
    pub const ALL: [Self; 2] = [Self::Main, Self::Archive];
}

pub fn is_channel_direct_messages(chat: i64) -> bool {
    // TDLib uses Telegram's dedicated dialog ID range for channel direct messages.
    (-4_000_000_000_000..=-2_002_147_483_649).contains(&chat)
}

pub enum TelegramUpdate {
    Authorization(AuthorizationState),
    File(TelegramFile),
    Chat(MediaPlaylist, Option<[bool; 2]>),
    ChatListMembership(i64, PersonalChatList, bool),
    ChatTitle(i64, String),
    ChatArtwork(i64, crate::media::RuntimeArtwork),
    ChatEmojiStatus(i64, Option<crate::model::EmojiStatus>),
    ChatAccentColor(i64, u32),
    Message {
        id: TrackId,
        track: Option<MediaTrack>,
    },
    Deleted {
        chat: i64,
        messages: Vec<i64>,
        from_cache: bool,
    },
}
#[derive(Debug)]
pub struct MediaPage {
    /// Highest server message ID before playable-media filtering.
    pub newest: i64,
    pub tracks: Vec<MediaTrack>,
    pub next: i64,
}
pub trait TelegramGateway: Send + Sync {
    fn search_media<'a>(
        &'a self,
        chat: i64,
        kind: MediaKind,
        cursor: i64,
        offset: i32,
        cancel: &'a CancellationToken,
    ) -> GatewayFuture<'a, MediaPage>;
    fn message<'a>(
        &'a self,
        id: TrackId,
        cancel: &'a CancellationToken,
    ) -> GatewayFuture<'a, RuntimeMedia>;
    fn file<'a>(
        &'a self,
        id: i64,
        cancel: &'a CancellationToken,
    ) -> GatewayFuture<'a, TelegramFile>;
    fn authenticate<'a>(
        &'a self,
        request: AuthRequest,
        cancel: &'a CancellationToken,
    ) -> GatewayFuture<'a, ()>;
}
impl AuthorizationState {
    pub fn delivery(&self) -> &str {
        if let Self::Code { delivery, .. } = self {
            delivery
        } else {
            ""
        }
    }
    pub fn email_code(&self) -> bool {
        matches!(self, Self::Code { email: true, .. })
    }
    pub fn can_resend(&self) -> bool {
        matches!(self, Self::Code { next: true, .. })
    }
    pub fn password_hint(&self) -> &str {
        if let Self::Password(hint) = self {
            hint
        } else {
            ""
        }
    }
}

/// Per media type, the total number of search matches and the returned (rank, message) pairs.
pub type ShuffleRanks = [(u32, Vec<(u32, i64)>); 3];

pub struct ShuffleSample {
    pub ranks: ShuffleRanks,
    pub tracks: Vec<MediaTrack>,
}
