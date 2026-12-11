//! The verified artwork clipboard for each platform.
//!
//! On Linux the patched GPUI backend (`gpui_linux`) proves a publication by
//! reading the selection back through the X11 or Wayland transfer. On macOS and
//! Windows the system clipboard is synchronous, so writing and reading it back
//! at once proves the same thing with the stock GPUI platform.
#[cfg(target_os = "linux")]
pub use gpui_linux::{
    ClipboardPublication, MAX_VERIFIED_CLIPBOARD_BYTES, VerifiedClipboardError,
    VerifiedClipboardHandle,
};

/// The GPUI platform for the app window and its artwork clipboard.
#[cfg(target_os = "linux")]
pub fn platform() -> (std::rc::Rc<dyn gpui_kit::Platform>, VerifiedClipboardHandle) {
    gpui_linux::linux_platform_with_verified_clipboard(gpui_kit::WindowingModes::all())
}

#[cfg(not(target_os = "linux"))]
pub use portable::*;

#[cfg(not(target_os = "linux"))]
mod portable {
    use gpui_kit::{ClipboardItem, Platform};
    use sha2::{Digest, Sha256};
    use std::cell::{Cell, RefCell};
    use std::rc::{Rc, Weak};
    use std::time::Duration;

    /// The same bound as the Linux transport: 36 MiB of artwork as base64.
    pub const MAX_VERIFIED_CLIPBOARD_BYTES: usize = 50_331_648 + 1024;

    #[allow(dead_code, reason = "the Linux transport reports every variant")]
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum VerifiedClipboardError {
        Busy,
        Unavailable,
        MissingFocus,
        MissingSerial,
        Cancelled,
        Replaced,
        Deadline,
        TooLarge,
        InvalidText,
        Transfer(String),
    }

    /// This proves a completed transport, not permission to delete artwork.
    #[derive(Debug, Clone)]
    pub struct ClipboardPublication {
        pub token: String,
        pub byte_length: usize,
        /// SHA-256 of the exact transported envelope.
        pub transport_sha256: String,
    }

    #[derive(Default)]
    struct State {
        next: Cell<u64>,
        current: RefCell<Option<String>>,
    }

    #[derive(Clone)]
    pub struct VerifiedClipboardHandle {
        platform: Weak<dyn Platform>,
        state: Rc<State>,
    }

    type Result<T> = std::result::Result<T, VerifiedClipboardError>;
    type LocalBoxFuture<T> = std::pin::Pin<Box<dyn std::future::Future<Output = T>>>;

    impl VerifiedClipboardHandle {
        pub fn publish(
            &self,
            text: String,
            _timeout: Duration,
        ) -> LocalBoxFuture<Result<ClipboardPublication>> {
            let result = self.publish_now(text);
            Box::pin(async move { result })
        }

        fn publish_now(&self, text: String) -> Result<ClipboardPublication> {
            if text.len() > MAX_VERIFIED_CLIPBOARD_BYTES {
                return Err(VerifiedClipboardError::TooLarge);
            }
            let platform = self
                .platform
                .upgrade()
                .ok_or(VerifiedClipboardError::Unavailable)?;
            self.cancel();
            platform.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            let actual = platform.read_from_clipboard().and_then(|item| item.text());
            if actual.as_deref() != Some(text.as_str()) {
                return Err(VerifiedClipboardError::Replaced);
            }
            let id = self.state.next.get() + 1;
            self.state.next.set(id);
            let token = format!("clipboard-{id}");
            *self.state.current.borrow_mut() = Some(token.clone());
            Ok(ClipboardPublication {
                token,
                byte_length: text.len(),
                transport_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
            })
        }

        pub fn read_current(
            &self,
            max_bytes: usize,
            _timeout: Duration,
        ) -> LocalBoxFuture<Result<Vec<u8>>> {
            let result = self
                .platform
                .upgrade()
                .ok_or(VerifiedClipboardError::Unavailable)
                .and_then(|platform| {
                    let text = platform
                        .read_from_clipboard()
                        .and_then(|item| item.text())
                        .ok_or(VerifiedClipboardError::InvalidText)?;
                    if text.len() > max_bytes {
                        return Err(VerifiedClipboardError::TooLarge);
                    }
                    Ok(text.into_bytes())
                });
            Box::pin(async move { result })
        }

        /// Local publication authority only; another program can still
        /// replace the clipboard.
        pub fn is_current(&self, publication: &ClipboardPublication) -> bool {
            self.state.current.borrow().as_deref() == Some(publication.token.as_str())
        }

        /// Retires acknowledgement authority; never clears the OS clipboard.
        pub fn cancel(&self) {
            self.state.current.borrow_mut().take();
        }
    }

    /// The GPUI platform for the app window and its artwork clipboard.
    pub fn platform() -> (Rc<dyn Platform>, VerifiedClipboardHandle) {
        let platform = gpui_kit::platform::current_platform(false);
        let handle = VerifiedClipboardHandle {
            platform: Rc::downgrade(&platform),
            state: Rc::default(),
        };
        (platform, handle)
    }
}
