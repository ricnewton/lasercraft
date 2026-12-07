//! Send the standard window-manager close request on the runner's private X11 display.
//!
//! Unlike `xdotool windowclose` (XDestroyWindow), WM_DELETE_WINDOW lets the
//! application's save/discard and processing guards decide whether the window
//! may close.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt as _, EventMask, Window};
use x11rb::rust_connection::RustConnection;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(crate) fn request_window_close(display: &str, window: &str) -> Result<()> {
    let window: Window = window.trim().parse()?;
    let (connection, _) = RustConnection::connect(Some(display))?;
    let protocols = connection
        .intern_atom(false, b"WM_PROTOCOLS")?
        .reply()?
        .atom;
    let delete = connection
        .intern_atom(false, b"WM_DELETE_WINDOW")?
        .reply()?
        .atom;
    let event = ClientMessageEvent::new(32, window, protocols, [delete, 0, 0, 0, 0]);
    connection
        .send_event(false, window, EventMask::NO_EVENT, event)?
        .check()?;
    connection.flush()?;
    Ok(())
}
