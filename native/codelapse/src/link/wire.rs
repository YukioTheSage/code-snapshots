//! Talks to the server. How a request looks is said in `server`.

use super::crypt::Keys;
use super::server::{ANSWER_WAITS, LARGEST_BODY};
use crate::engine::Hash;
use crate::engine::objects::{hash_from_hex, sha256};
use crate::util::hex;
use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;
use ureq::tls::{PemItem, RootCerts, TlsConfig, parse_pem};

pub struct Client {
    agent: ureq::Agent,
    server: String,
    permit: String,
    device: String,
}

/// What the server knows of a computer.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Found {
    pub device: String,
    pub number: u64,
    /// Seconds since it last asked for anything.
    pub quiet: Option<i64>,
    /// Only if it is newer than what was known. It is encrypted.
    state: Option<String>,
}

impl Found {
    pub fn state(&self) -> Option<Vec<u8>> {
        BASE64_STANDARD.decode(self.state.as_ref()?).ok()
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Answer {
    /// The clock of the server, in ms.
    pub now: i64,
    pub devices: Vec<Found>,
}

/// What became of a new state.
pub enum Put {
    Done,
    /// This content has to be there first.
    Lacks(Vec<Hash>),
    /// There is one with this number already.
    Old(u64),
}

impl Client {
    pub fn new(server: &str, permit: &str, device: &str) -> Client {
        // It is called old because it cannot stand up to quantum computers. Nothing here
        // depends on that, as all that is sent is encrypted with the secret of the link.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = TlsConfig::builder()
            .root_certs(trusted())
            .unversioned_rustls_crypto_provider(provider)
            .build();
        let config = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_connect(Some(Duration::from_secs(10)))
            .http_status_as_error(false)
            // A proxy or a login page in between must not get what is sent.
            .max_redirects(0)
            .user_agent("codelapse");
        // A proxy is for the way to the internet, and most cannot reach a computer nearby.
        let config = match is_nearby(server) {
            true => config.proxy(None),
            false => config,
        };
        Client {
            agent: config.build().into(),
            server: server.trim_end_matches('/').to_owned(),
            permit: permit.to_owned(),
            device: device.to_owned(),
        }
    }

    fn ask(
        &self,
        keys: &Keys,
        method: &str,
        place: &str,
        body: Option<&[u8]>,
        patience: Duration,
    ) -> Result<(u16, Vec<u8>)> {
        let sign = super::server::to_sign(
            method,
            place,
            &self.device,
            &sha256(body.unwrap_or_default()),
        );
        let url = format!("{}{place}", self.server);
        let headers = [
            ("x-codelapse-room", keys.room()),
            ("x-codelapse-sign", keys.sign(sign.as_bytes())),
            ("x-codelapse-permit", self.permit.clone()),
            ("x-codelapse-device", self.device.clone()),
        ];
        let answer = if let Some(body) = body {
            let mut request = self.agent.put(&url);
            for (name, value) in &headers {
                request = request.header(*name, value);
            }
            let request = request.config().timeout_global(Some(patience)).build();
            request.send(body)
        } else {
            let mut request = match method {
                "DELETE" => self.agent.delete(&url),
                _ => self.agent.get(&url),
            };
            for (name, value) in &headers {
                request = request.header(*name, value);
            }
            let request = request.config().timeout_global(Some(patience)).build();
            request.call()
        };
        let mut answer = answer.with_context(|| format!("Cannot reach {}", self.server))?;
        let status = answer.status().as_u16();
        let is_ours = answer.headers().contains_key("x-codelapse");
        let body = answer
            .body_mut()
            .with_config()
            .limit(LARGEST_BODY as u64 * 4);
        let data = body.read_to_vec();
        let data = data.with_context(|| format!("The answer of {} broke off", self.server))?;
        if !is_ours {
            bail!(
                "{} is no CodeLapse server (it answered with status {status})",
                self.server
            );
        }
        if !matches!(status, 200 | 404 | 409 | 410) {
            let why = String::from_utf8_lossy(&data);
            bail!("The server refused it: {}", why.trim());
        }
        Ok((status, data))
    }

    /// The states that are newer than the known ones. If there are none, the server waits
    /// with its answer until there is one, but not longer than this.
    pub fn states(&self, keys: &Keys, known: &[(String, u64)], wait: Duration) -> Result<Answer> {
        let known: Vec<_> = known
            .iter()
            .map(|(device, number)| format!("{device}:{number}"))
            .collect();
        let wait = wait.min(ANSWER_WAITS);
        let place = format!(
            "/v1/states?known={}&wait={}",
            known.join(","),
            wait.as_secs()
        );
        let patience = wait + Duration::from_secs(60);
        let (_, data) = self.ask(keys, "GET", &place, None, patience)?;
        serde_json::from_slice(&data).context("The answer of the server is damaged")
    }

    pub fn put_state(
        &self,
        keys: &Keys,
        number: u64,
        needs: &[Hash],
        sealed: &[u8],
    ) -> Result<Put> {
        let names: Vec<String> = needs.iter().map(|hash| keys.name_of(hash)).collect();
        let mut body = (names.len() as u32).to_le_bytes().to_vec();
        for name in &names {
            body.extend(hash_from_hex(name).expect("it was just made"));
        }
        body.extend(sealed);
        let place = format!("/v1/state?number={number}");
        let (status, data) =
            self.ask(keys, "PUT", &place, Some(&body), patience_for(body.len()))?;
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Told {
            lacks: Vec<String>,
            number: u64,
        }
        let told: Told = serde_json::from_slice(&data).unwrap_or_default();
        Ok(match status {
            200 => Put::Done,
            409 => {
                let lacks = names.iter().zip(needs);
                let lacks = lacks.filter(|(name, _)| told.lacks.contains(name));
                Put::Lacks(lacks.map(|(_, hash)| *hash).collect())
            }
            _ => Put::Old(told.number),
        })
    }

    pub fn put_blob(&self, keys: &Keys, hash: &Hash, data: &[u8]) -> Result<()> {
        let name = keys.name_of(hash);
        let sealed = keys.seal(&format!("blob {name}"), data);
        let place = format!("/v1/blob?name={name}");
        self.ask(
            keys,
            "PUT",
            &place,
            Some(&sealed),
            patience_for(sealed.len()),
        )?;
        Ok(())
    }

    /// Nothing if the server does not have it any more, as there is a newer state.
    pub fn blob(&self, keys: &Keys, hash: &Hash, most: usize) -> Result<Option<Vec<u8>>> {
        let name = keys.name_of(hash);
        let place = format!("/v1/blob?name={name}");
        let (status, sealed) =
            self.ask(keys, "GET", &place, None, patience_for(most.min(1 << 25)))?;
        if status != 200 {
            return Ok(None);
        }
        let data = keys.open(&format!("blob {name}"), &sealed, most)?;
        if sha256(&data) != *hash {
            bail!("The server sent something else than {}", hex(&hash[..6]));
        }
        Ok(Some(data))
    }

    /// Takes everything of this computer from the server.
    pub fn leave(&self, keys: &Keys, number: u64) -> Result<()> {
        let place = format!("/v1/state?number={number}");
        self.ask(keys, "DELETE", &place, None, Duration::from_secs(20))?;
        Ok(())
    }
}

/// Who may say that a server is the one it claims to be. As in other programs, a company or
/// a home with certificates of its own names them in SSL_CERT_FILE.
fn trusted() -> RootCerts {
    let path = std::env::var_os("SSL_CERT_FILE");
    let Some(data) = path.and_then(|path| std::fs::read(path).ok()) else {
        return RootCerts::WebPki;
    };
    let own = parse_pem(&data).filter_map(|item| match item {
        Ok(PemItem::Certificate(one)) => Some(one),
        _ => None,
    });
    RootCerts::Specific(Arc::new(own.collect()))
}

/// Whether the server is named by its address in a network, and not by a name.
fn is_nearby(server: &str) -> bool {
    let host = server.split_once("://").map_or(server, |(_, host)| host);
    let host = host.split('/').next().unwrap_or_default();
    host.parse::<std::net::SocketAddr>().is_ok()
        || host.parse::<std::net::IpAddr>().is_ok()
        || host.split(':').next() == Some("localhost")
}

/// Even a slow line gets this through: 20 KB in a second.
fn patience_for(bytes: usize) -> Duration {
    Duration::from_secs(30 + bytes as u64 / 20_000)
}
