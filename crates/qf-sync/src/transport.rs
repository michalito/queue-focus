use qf_core::sync::*;
use reqwest::{blocking::Client, redirect::Policy, Url};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    io::{self, Read},
    net::IpAddr,
    path::Path,
    time::Duration,
};

pub const CONFIG_FILE: &str = "sync-config.json";
const CONFIG_LIMIT: usize = 4096;

// Intentionally no derived Debug: the credential must never appear in a log.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub url: String,
    pub device: Id,
    pub token: String,
    pub allow_loopback_http: bool,
}
impl Config {
    pub fn load(directory: &Path) -> io::Result<Self> {
        let value: Self = read_private(&directory.join(CONFIG_FILE), CONFIG_LIMIT)?;
        value.endpoint().map_err(io::Error::other)?;
        Ok(value)
    }
    pub fn save(&self, directory: &Path) -> Result<(), qf_core::SaveError> {
        self.endpoint()
            .map_err(|e| qf_core::SaveError::BeforeCommit(io::Error::other(e)))?;
        save_private(&directory.join(CONFIG_FILE), self, CONFIG_LIMIT)
    }
    pub fn endpoint(&self) -> Result<Url, Failure> {
        if self.version != PROTOCOL_VERSION
            || self.device.is_nil()
            || self.token.is_empty()
            || self.token.len() > 256
            || !self.token.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err(Failure::Configuration(
                "invalid sync credentials or configuration version".into(),
            ));
        }
        let mut url = Url::parse(&self.url)
            .map_err(|_| Failure::Configuration("invalid server URL".into()))?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
            || url.host().is_none()
        {
            return Err(Failure::Configuration(
                "use the server origin URL without credentials, path, query or fragment".into(),
            ));
        }
        let loopback = url
            .host_str()
            .and_then(|s| {
                s.trim_start_matches('[')
                    .trim_end_matches(']')
                    .parse::<IpAddr>()
                    .ok()
            })
            .is_some_and(|ip| ip.is_loopback());
        if url.scheme() != "https"
            && !(url.scheme() == "http" && self.allow_loopback_http && loopback)
        {
            return Err(Failure::Configuration(
                "sync requires HTTPS (explicit loopback HTTP is available for local tests)".into(),
            ));
        }
        url.set_path("/v1/exchange");
        Ok(url)
    }
}

/// Why an exchange came to nothing.
///
/// Who said so matters more than the number it came with. Only what the
/// server itself refuses is worth stopping for, as only the user can put
/// that right. A proxy in front of it answers too, with a 404 or a page of
/// its own, while the server restarts or is being replaced, and that passes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No answer came, or not the whole of one.
    Network,
    /// What answered is not the sync server, or does not make itself clear:
    /// versions up to 0.7.2 say that they are busy in plain text.
    NoUsableAnswer {
        status: u16,
    },
    /// The server refused, in its own words.
    Refused {
        status: u16,
        reason: Option<Rejection>,
    },
    /// The server's answer is not one to this device.
    InvalidResponse,
    Configuration(String),
    Clock,
    /// The thread that talks to the server is gone.
    Stopped,
}
impl Failure {
    /// Whether the same request may do better later, with nothing changed.
    pub fn retryable(&self) -> bool {
        match self {
            Self::Network | Self::NoUsableAnswer { .. } | Self::Clock | Self::Stopped => true,
            Self::Refused { status, .. } => matches!(status, 408 | 429 | 500..=599),
            Self::InvalidResponse | Self::Configuration(_) => false,
        }
    }
    pub fn recovery_required(&self) -> bool {
        matches!(
            self,
            Self::Refused {
                status: 409,
                reason: Some(Rejection::WrongDataset | Rejection::HistoryMismatch)
            }
        )
    }
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network => f.write_str("No answer from the sync server."),
            Self::NoUsableAnswer { status } => write!(
                f,
                "No usable answer from the sync server (HTTP {status}). \
                 Changes are saved here meanwhile."
            ),
            Self::Refused {
                status: 401 | 403, ..
            } => {
                f.write_str("Sync credentials need attention. Pending commands have been retained.")
            }
            Self::Refused { .. } if self.recovery_required() => f.write_str(
                "Server history changed. Export this queue into a new directory to recover.",
            ),
            Self::Refused { status, .. } => write!(
                f,
                "Sync server returned HTTP {status}. Pending commands have been retained."
            ),
            Self::InvalidResponse => f.write_str(
                "Sync server returned an invalid response. Pending commands have been retained.",
            ),
            Self::Configuration(message) => f.write_str(message),
            Self::Clock => f.write_str("The boot clock is unavailable; sync will retry."),
            Self::Stopped => f.write_str(
                "Sync stopped on an internal error and is starting again. \
                 Pending commands have been retained.",
            ),
        }
    }
}
impl std::error::Error for Failure {}

pub struct Transport {
    client: Client,
    config: Config,
    endpoint: Url,
}
impl Transport {
    /// Construct on the worker thread or from the setup CLI.
    pub fn new(config: Config) -> Result<Self, Failure> {
        let endpoint = config.endpoint()?;
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(3))
            .redirect(Policy::none())
            .no_proxy()
            .user_agent(concat!("QueueFocus/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| Failure::Configuration("could not initialize HTTPS transport".into()))?;
        Ok(Self {
            client,
            config,
            endpoint,
        })
    }
    pub fn exchange(&self, request: &ExchangeRequest) -> Result<ExchangeResponse, Failure> {
        request
            .validate()
            .map_err(|_| Failure::Configuration("invalid exchange request".into()))?;
        let bytes = serde_json::to_vec(request)
            .map_err(|_| Failure::Configuration("cannot encode exchange request".into()))?;
        if bytes.len() > MAX_HTTP_BYTES {
            return Err(Failure::Configuration(
                "exchange request exceeds size limit".into(),
            ));
        }
        let response = self
            .client
            .post(self.endpoint.clone())
            .bearer_auth(&self.config.token)
            .header(DEVICE_HEADER, self.config.device.to_string())
            .header(ACCEPT_HEADER, ACCEPT_UNCHANGED)
            .header("content-type", "application/json")
            .body(bytes)
            .send()
            .map_err(|_| Failure::Network)?;
        let status = response.status().as_u16();
        let no_usable_answer = Failure::NoUsableAnswer { status };
        if response
            .content_length()
            .is_some_and(|n| n > MAX_HTTP_BYTES as u64)
        {
            return Err(no_usable_answer);
        }
        let mut bytes = Vec::new();
        response
            .take(MAX_HTTP_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Failure::Network)?;
        if bytes.len() > MAX_HTTP_BYTES {
            return Err(no_usable_answer);
        }
        if status != 200 {
            return Err(match refusal(&bytes) {
                Some(reason) => Failure::Refused { status, reason },
                None => no_usable_answer,
            });
        }
        let response: ExchangeResponse =
            serde_json::from_slice(&bytes).map_err(|_| no_usable_answer)?;
        if response.device != self.config.device || response.validate().is_err() {
            return Err(Failure::InvalidResponse);
        }
        Ok(response)
    }
}

/// The reason the server gives for a refusal, if `body` is one of its own:
/// an object with a message and a reason. It always sends both, a reason it
/// does not have as `null`, and nothing in front of it says no in just that
/// way. A reason this version does not know is still a refusal.
fn refusal(body: &[u8]) -> Option<Option<Rejection>> {
    let body: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(body).ok()?;
    body.get("message")?.as_str()?;
    let reason = body.get("reason")?;
    Some(serde_json::from_value(reason.clone()).unwrap_or(None))
}
