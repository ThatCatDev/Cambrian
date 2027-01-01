//! What the developer tools know, apart from how they are drawn: the
//! console's lines and a page's history. The browser draws them in panes
//! of its own; the build for other browsers hands them to a script.

pub mod console;
pub mod history;
