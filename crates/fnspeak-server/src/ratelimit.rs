// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Fixed-window rate limiting for the unauthenticated auth endpoints.
//! In memory, so limits are per instance.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How often expired windows are swept out of the map.
const PRUNE_EVERY: Duration = Duration::from_secs(60);

pub struct RateLimiter {
    state: Mutex<State>,
}

struct State {
    windows: HashMap<String, (Instant, u32)>,
    last_prune: Instant,
}

impl Default for RateLimiter {
    fn default() -> Self {
        RateLimiter { state: Mutex::new(State { windows: HashMap::new(), last_prune: Instant::now() }) }
    }
}

impl RateLimiter {
    /// Count one hit against `key`; false once it's over `limit` per `window`.
    pub fn allow(&self, key: &str, limit: u32, window: Duration) -> bool {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        // Sweep on a timer, not on size, so expired keys don't sit around
        // and a full map isn't rescanned on every call.
        if now.duration_since(state.last_prune) >= PRUNE_EVERY {
            state.windows.retain(|_, (start, _)| now.duration_since(*start) < window);
            state.last_prune = now;
        }
        let entry = state.windows.entry(key.to_string()).or_insert((now, 0));
        if now.duration_since(entry.0) >= window {
            *entry = (now, 0);
        }
        entry.1 += 1;
        entry.1 <= limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_per_key() {
        let rl = RateLimiter::default();
        let w = Duration::from_secs(60);
        assert!(rl.allow("a", 2, w));
        assert!(rl.allow("a", 2, w));
        assert!(!rl.allow("a", 2, w));
        assert!(rl.allow("b", 2, w));
    }

    #[test]
    fn expired_windows_are_swept() {
        let rl = RateLimiter::default();
        let w = Duration::from_millis(1);
        for i in 0..100 {
            rl.allow(&format!("k{i}"), 5, w);
        }
        // Pretend the last sweep was long ago, then let the windows lapse.
        rl.state.lock().unwrap().last_prune -= PRUNE_EVERY;
        std::thread::sleep(Duration::from_millis(5));
        rl.allow("fresh", 5, w);
        assert_eq!(rl.state.lock().unwrap().windows.len(), 1);
    }
}
