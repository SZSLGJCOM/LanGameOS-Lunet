//! Zero is idle. Guest handles start at [`GUEST_HANDLE_BASE`], below that are stream sessions.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeInputRoute {
    None,
    Guest,
    Stream,
}

pub const GUEST_HANDLE_BASE: u64 = 1 << 48;

pub fn native_input_route(handle: i64) -> NativeInputRoute {
    if handle == 0 {
        NativeInputRoute::None
    } else if u64::try_from(handle).is_ok_and(|value| value >= GUEST_HANDLE_BASE) {
        NativeInputRoute::Guest
    } else {
        NativeInputRoute::Stream
    }
}

pub fn dispatch_release_pointer<G, S, E>(
    handle: i64,
    on_guest: G,
    on_stream: S,
) -> Result<(), E>
where
    G: FnOnce() -> Result<(), E>,
    S: FnOnce() -> Result<(), E>,
{
    match native_input_route(handle) {
        NativeInputRoute::None => Ok(()),
        NativeInputRoute::Guest => on_guest(),
        NativeInputRoute::Stream => on_stream(),
    }
}

#[cfg(test)]
#[path = "android_input_route_tests.rs"]
mod tests;
