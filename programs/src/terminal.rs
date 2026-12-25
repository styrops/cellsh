//! The terminal of the person, for programs that fill the screen. Only
//! cellsh has these functions, so elsewhere there is no terminal.

#[cfg(target_arch = "wasm32")]
mod cell {
    #[link(wasm_import_module = "cellsh")]
    unsafe extern "C" {
        pub fn terminal_size(at: *mut u16) -> i32;
        pub fn terminal_raw(on: u32) -> i32;
        pub fn terminal_wait(milliseconds: u32) -> i32;
    }
}

/// Columns and rows, or `None` without a terminal.
#[cfg(target_arch = "wasm32")]
pub fn size() -> Option<(usize, usize)> {
    let mut size = [0u16; 2];
    // SAFETY: the function writes two numbers, for which there is room.
    let error = unsafe { cell::terminal_size(size.as_mut_ptr()) };
    (error == 0).then_some((size[0].into(), size[1].into()))
}

/// Asks for each key at once. False if there is no terminal.
#[cfg(target_arch = "wasm32")]
pub fn set_raw(on: bool) -> bool {
    // SAFETY: the function touches no memory.
    unsafe { cell::terminal_raw(on.into()) == 0 }
}

/// Waits for a key. True if there is one.
#[cfg(target_arch = "wasm32")]
pub fn wait(milliseconds: u32) -> bool {
    // SAFETY: the function touches no memory.
    unsafe { cell::terminal_wait(milliseconds) == 1 }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn size() -> Option<(usize, usize)> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
pub fn set_raw(_: bool) -> bool {
    false
}

#[cfg(not(target_arch = "wasm32"))]
pub fn wait(_: u32) -> bool {
    false
}
