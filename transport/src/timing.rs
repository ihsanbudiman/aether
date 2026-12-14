use hyper_util::client::legacy::connect::HttpInfo;
use std::{
    collections::VecDeque,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Offsets are relative to dispatch of this hop, not the initial request.
/// Reqwest exposes complete headers, not wire TTFB or DNS/TCP/TLS boundaries.
pub struct Hop {
    pub status: u16,
    pub headers: Duration,
    pub first_body: Option<Duration>,
    pub body: Option<Duration>,
    pub connection: Connection,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Connection {
    Unknown,
    FirstObserved,
    LikelyReused,
}

type Pair = (SocketAddr, SocketAddr);
#[derive(Default, Clone)]
pub(super) struct Recent(Arc<Mutex<VecDeque<(Pair, Instant)>>>);
impl Recent {
    // The connector doesn't expose a pool-hit flag. Don't infer reuse from
    // the server alone, or expose either address in the response or reports.
    pub fn observe(&self, response: &reqwest::Response) -> Connection {
        let Some(info) = response.extensions().get::<HttpInfo>() else {
            return Connection::Unknown;
        };
        let pair = (info.local_addr(), info.remote_addr());
        let Ok(mut recent) = self.0.lock() else {
            return Connection::Unknown;
        };
        let mut seen = false;
        recent.retain(|(key, at)| {
            if at.elapsed() > Duration::from_secs(90) {
                return false;
            }
            if *key == pair {
                seen = true;
                return false;
            }
            true
        });
        if recent.len() >= 128 {
            recent.pop_front();
        }
        recent.push_back((pair, Instant::now()));
        if seen {
            Connection::LikelyReused
        } else {
            Connection::FirstObserved
        }
    }
}
