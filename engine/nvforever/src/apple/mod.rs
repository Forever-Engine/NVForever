//! What the Apple platforms share (docs/design/apple-platforms.md): MetalFX upscaling on the
//! Metal renderer (`apple_metal`: macOS and iPadOS) and the UIKit side of iPad
//! (`uikit`: physical keyboard, mouse and game controllers through GameController). `build.rs`
//! sets both names.

#[cfg(apple_metal)]
pub(crate) mod metalfx;
#[cfg(any(uikit, test))]
pub(crate) mod gamepad;
#[cfg(any(uikit, test))]
pub(crate) mod input_queue;
#[cfg(uikit)]
pub(crate) mod ios_input;
