//! Whether a `set*id` request leaves the process credentials exactly as they are.
//!
//! The Android app sandbox rejects every `set*id` call, including ones that would change nothing.
//! Programs that drop privileges defensively (Xwayland's `xkbcomp` spawn, xterm, Steam helpers)
//! treat that failure as fatal. A request that changes nothing is answered locally; every other
//! request still goes to the kernel and fails there.

/// `(uid_t)-1`: "leave this id unchanged".
pub const KEEP: u32 = u32::MAX;

/// `setres*id(r, e, s)` changes nothing when every requested id is [`KEEP`] or already equal
/// to the corresponding current id.
pub fn res_is_noop(current: [u32; 3], requested: [u32; 3]) -> bool {
    current.iter().zip(requested).all(|(&cur, req)| req == KEEP || req == cur)
}

/// `set*id(x)` / `sete*id(x)` changes nothing only when all three ids already equal `x`
/// (an unprivileged `setuid` may otherwise move the effective id).
pub fn single_is_noop(current: [u32; 3], id: u32) -> bool {
    id != KEEP && current.iter().all(|&cur| cur == id)
}

/// `setre*id(r, e)`: as [`res_is_noop`], and the saved id must already equal the effective id
/// (the kernel may otherwise rewrite it).
pub fn re_is_noop(current: [u32; 3], r: u32, e: u32) -> bool {
    res_is_noop(current, [r, e, KEEP]) && current[1] == current[2]
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAME: [u32; 3] = [10284, 10284, 10284];

    #[test]
    fn same_ids_are_noops() {
        assert!(single_is_noop(SAME, 10284));
        assert!(res_is_noop(SAME, [KEEP, 10284, KEEP]));
        assert!(re_is_noop(SAME, 10284, KEEP));
    }

    #[test]
    fn real_changes_go_to_the_kernel() {
        assert!(!single_is_noop(SAME, 0));
        assert!(!single_is_noop(SAME, KEEP));
        assert!(!res_is_noop(SAME, [0, KEEP, KEEP]));
        assert!(!single_is_noop([10284, 0, 0], 10284));
        assert!(!re_is_noop([10284, 10284, 0], KEEP, KEEP));
    }
}
