//! Gesture tokens: proof that a request follows a user's action on the plugin's own
//! interface (`docs/plugins/host-api.md`, section 4).
//!
//! Every delivery caused by such an action (`command`, `component_action`) carries a
//! token minted here. Requests that need a gesture (`clipboard_write`, `settings_open`,
//! `modal_open`, `menu_open`, `capability_request`) name it, and the browser redeems it:
//! a token is the plugin's own, at most 2 s old and good for one such request. The
//! randomness comes from the caller, so the rules are tested with fixed tokens.

use ipc::names::Token;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long a token is good for.
pub const VALID_FOR: Duration = Duration::from_secs(2);
/// Tokens kept per plugin; older ones are forgotten (a plugin cannot use more within
/// 2 s than the user can make gestures).
const KEPT: usize = 16;

/// One plugin's outstanding gesture tokens.
#[derive(Debug, Clone, Default)]
pub struct Gestures {
    tokens: VecDeque<(Token, Instant)>,
}

impl Gestures {
    /// Records `token` (random, from the caller) as minted at `now`.
    pub fn mint(&mut self, token: Token, now: Instant) {
        self.tokens
            .retain(|(_, at)| now.saturating_duration_since(*at) < VALID_FOR);
        if self.tokens.len() >= KEPT {
            self.tokens.pop_front();
        }
        self.tokens.push_back((token, now));
    }

    /// Uses `token` at `now`: true once for a token this plugin was given less than 2 s
    /// ago; false for any other, and for the same token a second time.
    pub fn redeem(&mut self, token: &Token, now: Instant) -> bool {
        let Some(i) = self.tokens.iter().position(|(t, _)| t == token) else {
            return false;
        };
        let (_, at) = self.tokens.remove(i).unwrap_or((token.clone(), now));
        now.saturating_duration_since(at) < VALID_FOR
    }
}

/// A token from 18 random bytes (base64url, 24 characters, 144 bits).
pub fn token_from(random: [u8; 18]) -> Option<Token> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut text = String::with_capacity(24);
    for chunk in random.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        for shift in [18, 12, 6, 0] {
            text.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
        }
    }
    Token::new(text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(n: u8) -> Token {
        token_from([n; 18]).unwrap()
    }

    #[test]
    fn a_token_is_good_once_within_two_seconds() {
        let now = Instant::now();
        let mut gestures = Gestures::default();
        gestures.mint(token(1), now);
        assert!(gestures.redeem(&token(1), now + Duration::from_millis(1999)));
        assert!(
            !gestures.redeem(&token(1), now + Duration::from_millis(1999)),
            "reused"
        );
        gestures.mint(token(2), now);
        assert!(!gestures.redeem(&token(2), now + VALID_FOR), "expired");
        assert!(!gestures.redeem(&token(3), now), "never minted");
    }

    #[test]
    fn tokens_are_per_plugin() {
        let now = Instant::now();
        let mut a = Gestures::default();
        let mut b = Gestures::default();
        a.mint(token(1), now);
        assert!(!b.redeem(&token(1), now), "another plugin's token");
        assert!(a.redeem(&token(1), now));
    }

    #[test]
    fn many_gestures_keep_the_newest_tokens() {
        let now = Instant::now();
        let mut gestures = Gestures::default();
        for n in 0..=KEPT as u8 {
            gestures.mint(token(n), now);
        }
        assert!(!gestures.redeem(&token(0), now), "the oldest was forgotten");
        assert!(gestures.redeem(&token(KEPT as u8), now));
    }

    #[test]
    fn tokens_have_the_protocols_form_and_differ_with_their_bytes() {
        let a = token_from([0; 18]).unwrap();
        let b = token_from([255; 18]).unwrap();
        assert_eq!(a.as_str(), "AAAAAAAAAAAAAAAAAAAAAAAA");
        assert_eq!(b.as_str(), "________________________");
        let mut bytes = [0u8; 18];
        bytes[17] = 1;
        assert_eq!(
            token_from(bytes).unwrap().as_str(),
            "AAAAAAAAAAAAAAAAAAAAAAAB"
        );
    }
}
