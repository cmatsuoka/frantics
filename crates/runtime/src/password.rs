//! Password obfuscation and exit gating. Stored passwords use a weak XOR
//! plus offset cipher (only for obfuscation, not security); the exit guard
//! decides whether user input means "prompt for password" or "quit".

use alloc::vec::Vec;

use crate::host::InputEvent;

pub const PASSWORD_FIELD_BYTES: usize = 40;
pub const PASSWORD_MAX_PLAIN: usize = PASSWORD_FIELD_BYTES - 1;
/// Mouse travel (manhattan distance) beyond this counts as an exit drag.
pub const DRAG_THRESHOLD: i32 = 3;

const KEY: &[u8] = b"Dynamix, JTP - Jeff Tunnell Productions";

/// Encodes `plain` with the key stream, NUL-terminated, truncated to the
/// field capacity and key length.
pub fn encode(plain: &[u8]) -> Vec<u8> {
    let len = plain.len().min(PASSWORD_MAX_PLAIN).min(KEY.len());
    let mut out = Vec::with_capacity(len + 1);
    for index in 0..len {
        out.push((plain[index] ^ KEY[index]).wrapping_add(0x21));
    }
    out.push(0);
    out
}

/// Inverse of [`encode`]; stops at the first NUL byte.
pub fn decode(stored: &[u8]) -> Vec<u8> {
    let body = stored.split(|&byte| byte == 0).next().unwrap_or(&[]);
    let len = body.len().min(PASSWORD_MAX_PLAIN).min(KEY.len());
    let mut out = Vec::with_capacity(len);
    for index in 0..len {
        out.push(body[index].wrapping_sub(0x21) ^ KEY[index]);
    }
    out
}

/// Compares `plain` against a stored encoding without decoding it back.
pub fn verify(plain: &[u8], stored: &[u8]) -> bool {
    let encoded = encode(plain);
    let encoded_body = &encoded[..encoded.len().saturating_sub(1)];
    let stored_body = stored.split(|&byte| byte == 0).next().unwrap_or(&[]);
    encoded_body == stored_body
}

pub fn password_set(stored: &[u8]) -> bool {
    !stored.split(|&byte| byte == 0).next().unwrap_or(&[]).is_empty()
}

/// What the host should do in response to an exit attempt.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ExitAction {
    Ignore,
    /// A password is set: ask the user for it before closing.
    Prompt,
    Close,
}

/// Watches input for exit gestures and enforces the password gate. While
/// the gate is active further gestures are ignored until resolved or
/// cancelled.
pub struct ExitGuard {
    stored: Vec<u8>,
    drag_origin: Option<(i32, i32)>,
    drag_exit: bool,
    gate_active: bool,
}

impl ExitGuard {
    pub fn new(stored: Vec<u8>) -> Self {
        Self {
            stored,
            drag_origin: None,
            // Drag-to-exit has no meaning on the web target, so it starts
            // disabled there; other hosts can enable it again.
            drag_exit: !cfg!(target_arch = "wasm32"),
            gate_active: false,
        }
    }

    pub fn set_drag_exit(&mut self, enabled: bool) {
        self.drag_exit = enabled;
        if !enabled {
            self.drag_origin = None;
        }
    }

    pub fn drag_exit_enabled(&self) -> bool {
        self.drag_exit
    }

    pub fn set_password(&mut self, stored: Vec<u8>) {
        self.stored = stored;
    }

    pub fn has_password(&self) -> bool {
        password_set(&self.stored)
    }

    pub fn gate_active(&self) -> bool {
        self.gate_active
    }

    pub fn handle_input(&mut self, event: &InputEvent) -> ExitAction {
        match *event {
            InputEvent::Char(_) | InputEvent::KeyDown(_) | InputEvent::ButtonDown { .. } => {
                self.run_gate()
            }
            InputEvent::MouseMove { x, y, .. } => {
                if !self.drag_exit || self.gate_active {
                    return ExitAction::Ignore;
                }
                let Some(origin) = self.drag_origin else {
                    self.drag_origin = Some((x, y));
                    return ExitAction::Ignore;
                };
                let moved = x.abs_diff(origin.0).saturating_add(y.abs_diff(origin.1));
                if moved > DRAG_THRESHOLD.unsigned_abs() {
                    self.drag_origin = None;
                    self.run_gate()
                } else {
                    ExitAction::Ignore
                }
            }
            InputEvent::ActivationLost => {
                if self.has_password() {
                    ExitAction::Ignore
                } else {
                    self.run_gate()
                }
            }
        }
    }

    fn run_gate(&mut self) -> ExitAction {
        if self.gate_active {
            return ExitAction::Ignore;
        }
        if self.has_password() {
            self.gate_active = true;
            ExitAction::Prompt
        } else {
            ExitAction::Close
        }
    }

    /// Closes the gate and reports whether the typed password matched.
    /// Resolving without an active gate returns false.
    pub fn resolve_gate(&mut self, attempt: Option<&[u8]>) -> bool {
        if !self.gate_active {
            return false;
        }
        self.gate_active = false;
        matches!(attempt, Some(typed) if verify(typed, &self.stored))
    }

    pub fn cancel_gate(&mut self) {
        self.gate_active = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_matches_the_obfuscation_algorithm() {
        let encoded = encode(b"abc");
        assert_eq!(encoded, vec![
            (b'a' ^ KEY[0]).wrapping_add(0x21),
            (b'b' ^ KEY[1]).wrapping_add(0x21),
            (b'c' ^ KEY[2]).wrapping_add(0x21),
            0,
        ]);
        assert_eq!(encode(b""), vec![0]);
        assert_eq!(decode(&encoded), b"abc".to_vec());
        assert!(verify(b"abc", &encoded));
        assert!(verify(b"abc", &encoded[..3]));
        assert!(verify(b"", b""));
        assert!(!verify(b"abd", &encoded));
    }

    #[test]
    fn encode_bounds_the_field_and_stays_invertible() {
        let plain = b"0123456789012345678901234567890123456789";
        let encoded = encode(plain);
        assert_eq!(encoded.len(), PASSWORD_MAX_PLAIN + 1);
        assert_eq!(decode(&encoded), plain[..PASSWORD_MAX_PLAIN].to_vec());
    }

    #[test]
    fn exit_guard_handles_gestures_drag_gate_and_password() {
        let mut guard = ExitGuard::new(Vec::new());
        assert_eq!(guard.handle_input(&InputEvent::KeyDown(27)), ExitAction::Close);
        assert_eq!(guard.handle_input(&InputEvent::ActivationLost), ExitAction::Close);

        guard.set_password(encode(b"secret")[..6].to_vec());
        assert!(guard.has_password());
        assert_eq!(guard.handle_input(&InputEvent::ActivationLost), ExitAction::Ignore);
        assert_eq!(guard.handle_input(&InputEvent::MouseMove { x: 10, y: 10, mask: 0 }), ExitAction::Ignore);
        assert_eq!(guard.handle_input(&InputEvent::MouseMove { x: 11, y: 11, mask: 0 }), ExitAction::Ignore);
        assert_eq!(guard.handle_input(&InputEvent::MouseMove { x: 14, y: 10, mask: 0 }), ExitAction::Prompt);
        assert!(guard.gate_active());
        assert_eq!(guard.handle_input(&InputEvent::Char(b'x' as u32)), ExitAction::Ignore);
        assert!(!guard.resolve_gate(Some(b"wrong")));
        assert!(!guard.gate_active());
        assert_eq!(guard.handle_input(&InputEvent::Char(b'x' as u32)), ExitAction::Prompt);
        assert!(guard.resolve_gate(Some(b"secret")));
        assert!(!guard.gate_active());
    }

    #[test]
    fn mouse_motion_during_gate_does_not_arm_drag_origin() {
        let mut guard = ExitGuard::new(encode(b"secret"));
        assert_eq!(guard.handle_input(&InputEvent::ButtonDown { x: 3, y: 4, button: 0 }), ExitAction::Prompt);
        assert!(guard.gate_active());
        assert_eq!(guard.handle_input(&InputEvent::MouseMove { x: 0, y: 0, mask: 0 }), ExitAction::Ignore);
        guard.cancel_gate();
        assert!(!guard.gate_active());
        assert_eq!(guard.handle_input(&InputEvent::MouseMove { x: 10, y: 10, mask: 0 }), ExitAction::Ignore);
        assert_eq!(guard.handle_input(&InputEvent::MouseMove { x: 11, y: 10, mask: 0 }), ExitAction::Ignore);

        let mut guard = ExitGuard::new(encode(b"secret"));
        assert_eq!(guard.handle_input(&InputEvent::Char(b'a' as u32)), ExitAction::Prompt);
        assert_eq!(guard.handle_input(&InputEvent::MouseMove { x: 5, y: 5, mask: 0 }), ExitAction::Ignore);
        assert!(!guard.resolve_gate(Some(b"wrong")));
        assert!(!guard.gate_active());
        assert_eq!(guard.handle_input(&InputEvent::MouseMove { x: 20, y: 20, mask: 0 }), ExitAction::Ignore);
    }

    #[test]
    fn drag_exit_can_be_switched_off_by_the_host() {
        let mut guard = ExitGuard::new(encode(b"secret"));
        assert_eq!(guard.drag_exit_enabled(), !cfg!(target_arch = "wasm32"));
        guard.set_drag_exit(false);
        assert_eq!(guard.handle_input(&InputEvent::MouseMove { x: 0, y: 0, mask: 0 }), ExitAction::Ignore);
        assert_eq!(guard.handle_input(&InputEvent::MouseMove { x: 40, y: 40, mask: 0 }), ExitAction::Ignore);
        assert!(!guard.gate_active());
        guard.set_drag_exit(true);
        assert_eq!(guard.handle_input(&InputEvent::MouseMove { x: 100, y: 100, mask: 0 }), ExitAction::Ignore);
        assert_eq!(guard.handle_input(&InputEvent::MouseMove { x: 104, y: 100, mask: 0 }), ExitAction::Prompt);
    }

    #[test]
    fn drag_threshold_survives_extreme_coordinates() {
        let mut guard = ExitGuard::new(encode(b"secret"));
        assert_eq!(
            guard.handle_input(&InputEvent::MouseMove { x: 0, y: 0, mask: 0 }),
            ExitAction::Ignore
        );
        assert_eq!(
            guard.handle_input(&InputEvent::MouseMove { x: i32::MIN, y: 0, mask: 0 }),
            ExitAction::Prompt
        );
        assert!(guard.gate_active());
        assert_eq!(
            guard.handle_input(&InputEvent::MouseMove { x: 1, y: 1, mask: 0 }),
            ExitAction::Ignore
        );

        let mut guard = ExitGuard::new(encode(b"secret"));
        assert_eq!(
            guard.handle_input(&InputEvent::MouseMove {
                x: i32::MAX,
                y: i32::MAX,
                mask: 0
            }),
            ExitAction::Ignore
        );
        assert_eq!(
            guard.handle_input(&InputEvent::MouseMove {
                x: i32::MIN,
                y: i32::MIN,
                mask: 0
            }),
            ExitAction::Prompt
        );
        assert!(guard.gate_active());
    }

    #[test]
    fn password_presence_and_gate_cancellation_and_reentrancy() {
        assert!(!password_set(b""));
        assert!(!password_set(b"\0\0\0"));
        assert!(password_set(&encode(b"x")));
        assert_eq!(decode(&encode(b"abc")), b"abc".to_vec());

        let mut guard = ExitGuard::new(encode(b"secret"));
        assert!(guard.has_password());
        assert!(!guard.resolve_gate(Some(b"secret")));
        assert_eq!(
            guard.handle_input(&InputEvent::ButtonDown { x: 1, y: 2, button: 0 }),
            ExitAction::Prompt
        );
        assert!(guard.gate_active());
        assert_eq!(
            guard.handle_input(&InputEvent::KeyDown(13)),
            ExitAction::Ignore
        );
        guard.cancel_gate();
        assert!(!guard.gate_active());
        assert_eq!(
            guard.handle_input(&InputEvent::ActivationLost),
            ExitAction::Ignore
        );
        assert_eq!(
            guard.handle_input(&InputEvent::Char(b'a' as u32)),
            ExitAction::Prompt
        );
        assert!(!guard.resolve_gate(None));
        assert!(!guard.gate_active());
        assert!(!verify(b"sec", &encode(b"secret")));
        assert!(verify(b"secret", &encode(b"secret")));
    }

}
