//! The system calls that are refused in the sandbox: a program for the kernel
//! (`seccomp`), which `bwrap` sets before it starts anything inside. Nobody
//! inside can take it away.
//!
//! It names what is refused, and lets all else through. The sandbox does not
//! hang on it: the border are the namespaces, and this keeps programs from parts
//! of Linux that had many defects, and that programs here do not need.
//!
//! | Refused | The program sees |
//! |---|---|
//! | A call of [`REFUSED`] | The error `ENOSYS`, as if Linux did not have it. Libraries then take another way |
//! | A socket of another kind than [`FAMILIES`] | `EAFNOSUPPORT` |
//! | Changing the limit for core files | `EPERM` |
//! | Any call by the 32-bit way (`int 0x80`) or by x32 | The signal `SIGSYS` |

/// The signal for calls by another way than `syscall` with 64 bits. Their
/// numbers mean other calls, so they would get round the list. A program can
/// send itself this signal too.
pub const SIGSYS: u8 = 31;

/// The numbers are those of x86-64, which never change.
const REFUSED: [(u32, &str); 19] = [
    // Programs for the kernel, and its counters.
    (321, "bpf"),
    (298, "perf_event_open"),
    // Work that the kernel does by itself, past a list like this one.
    (425, "io_uring_setup"),
    (426, "io_uring_enter"),
    (427, "io_uring_register"),
    // Lets a program hold the kernel in the middle of a copy.
    (323, "userfaultfd"),
    // The keys of the account. They are not in any namespace.
    (248, "add_key"),
    (249, "request_key"),
    (250, "keyctl"),
    // Takes an open file from another process, such as the starter or GDB.
    (438, "pidfd_getfd"),
    // Opens files by number, and not by a path in the sandbox.
    (304, "open_by_handle_at"),
    // Reports on files of the whole disk.
    (300, "fanotify_init"),
    // Segments for programs with 16 bits.
    (154, "modify_ldt"),
    // Messages of the kernel.
    (103, "syslog"),
    // A new kernel, or parts of one. They need an administrator anyway.
    (175, "init_module"),
    (313, "finit_module"),
    (176, "delete_module"),
    (246, "kexec_load"),
    (320, "kexec_file_load"),
];

/// `AF_UNIX`, `AF_INET` and `AF_INET6`. Others, such as `AF_VSOCK`, are not all
/// held by a network of its own.
const FAMILIES: [u32; 3] = [1, 2, 10];

const SOCKET: u32 = 41;
const SOCKETPAIR: u32 = 53;
const SETRLIMIT: u32 = 160;
const PRLIMIT64: u32 = 302;
const RLIMIT_CORE: u32 = 4;

// Of linux/audit.h and linux/seccomp.h.
const X86_64: u32 = 0xc000_003e;
const ALLOW: u32 = 0x7fff_0000;
const TRAP: u32 = 0x0003_0000;
const ERROR: u32 = 0x0005_0000;
const EPERM: u32 = 1;
const ENOSYS: u32 = 38;
const EAFNOSUPPORT: u32 = 97;

/// Calls by x32 have this added to their number. From twice that on, there are
/// none at all.
const X32: u32 = 0x4000_0000;

// Where the kernel puts what the program looks at. An argument has 64 bits, with
// the lower half first.
const NUMBER: u32 = 0;
const WAY: u32 = 4;
const fn argument(index: u32) -> u32 {
    16 + 8 * index
}

/// One step: what to do, how many steps to leave out if it is so and if it is
/// not, and a number.
type Step = (u16, u8, u8, u32);

const fn load(at: u32) -> Step {
    (0x20, 0, 0, at)
}
const fn is(value: u32, so: u8, not: u8) -> Step {
    (0x15, so, not, value)
}
const fn is_at_least(value: u32, so: u8, not: u8) -> Step {
    (0x35, so, not, value)
}
const fn answer(value: u32) -> Step {
    (0x06, 0, 0, value)
}

fn steps() -> Vec<Step> {
    let mut steps = vec![
        load(WAY),
        is(X86_64, 1, 0),
        answer(TRAP),
        load(NUMBER),
        is_at_least(X32, 0, 2),
        is_at_least(2 * X32, 1, 0),
        answer(TRAP),
    ];
    for (number, _) in REFUSED {
        steps.extend([is(number, 0, 1), answer(ERROR | ENOSYS)]);
    }
    let [unix, inet, inet6] = FAMILIES;
    steps.extend([
        is(SOCKET, 1, 0),
        is(SOCKETPAIR, 0, 6),
        load(argument(0)),
        is(unix, 3, 0),
        is(inet, 2, 0),
        is(inet6, 1, 0),
        answer(ERROR | EAFNOSUPPORT),
        answer(ALLOW),
    ]);
    // With any other limit than the 1 that `enter` sets, a crash can start a
    // program outside. The kernel looks only at the lower half of the name.
    steps.extend([
        is(SETRLIMIT, 0, 4),
        load(argument(0)),
        is(RLIMIT_CORE, 0, 1),
        answer(ERROR | EPERM),
        answer(ALLOW),
    ]);
    // This one also reads limits. It sets one only if there is a third argument,
    // a pointer, of which both halves count.
    steps.extend([
        is(PRLIMIT64, 0, 8),
        load(argument(1)),
        is(RLIMIT_CORE, 0, 5),
        load(argument(2)),
        is(0, 0, 2),
        load(argument(2) + 4),
        is(0, 1, 0),
        answer(ERROR | EPERM),
        answer(ALLOW),
    ]);
    steps.push(answer(ALLOW));
    steps
}

/// For `bwrap --seccomp`.
pub fn program() -> Vec<u8> {
    let mut bytes = Vec::new();
    for (what, so, not, value) in steps() {
        bytes.extend(what.to_ne_bytes());
        bytes.extend([so, not]);
        bytes.extend(value.to_ne_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    const I386: u32 = 0x4000_0003;

    /// What the kernel would answer.
    fn run(way: u32, number: u32, arguments: [u64; 3]) -> u32 {
        let steps = steps();
        let (mut at, mut value) = (0, 0);
        loop {
            let (what, so, not, operand) = steps[at];
            at += 1;
            let is_so = match what {
                0x20 => {
                    value = match operand {
                        NUMBER => number,
                        WAY => way,
                        _ => {
                            let (index, rest) = ((operand - 16) / 8, (operand - 16) % 8);
                            (arguments[index as usize] >> (8 * rest)) as u32
                        }
                    };
                    continue;
                }
                0x15 => value == operand,
                0x35 => value >= operand,
                0x06 => return operand,
                _ => panic!("no such step: {what}"),
            };
            at += usize::from(if is_so { so } else { not });
        }
    }

    #[test]
    fn exactly_the_named_calls_are_refused() {
        for number in 0..1000 {
            let expected = match number {
                _ if REFUSED.iter().any(|(one, _)| *one == number) => ERROR | ENOSYS,
                // No kind of socket has the number 0.
                SOCKET | SOCKETPAIR => ERROR | EAFNOSUPPORT,
                _ => ALLOW,
            };
            assert_eq!(run(X86_64, number, [0; 3]), expected, "{number}");
        }
        // What is no call at all is left to the kernel.
        for number in [2 * X32, u32::MAX] {
            assert_eq!(run(X86_64, number, [0; 3]), ALLOW);
        }
    }

    #[test]
    fn other_ways_are_refused_with_every_number() {
        for number in [0, 39, 160, 1000, u32::MAX] {
            assert_eq!(run(I386, number, [0; 3]), TRAP);
        }
        for number in [X32, X32 + 39, 2 * X32 - 1] {
            assert_eq!(run(X86_64, number, [0; 3]), TRAP);
        }
    }

    #[test]
    fn three_kinds_of_sockets_are_allowed() {
        for number in [SOCKET, SOCKETPAIR] {
            for family in 0..100 {
                let expected = match family {
                    1 | 2 | 10 => ALLOW,
                    _ => ERROR | EAFNOSUPPORT,
                };
                // The kernel does not look at the upper half.
                for upper in [0, 1 << 32] {
                    assert_eq!(run(X86_64, number, [family | upper, 0, 0]), expected);
                }
            }
        }
    }

    #[test]
    fn only_the_limit_for_core_files_stays() {
        let refused = ERROR | EPERM;
        for upper in [0, 1 << 32] {
            assert_eq!(run(X86_64, SETRLIMIT, [4 | upper, 1, 0]), refused);
            assert_eq!(run(X86_64, SETRLIMIT, [7 | upper, 1, 0]), ALLOW);
            for pointer in [1, 1 << 32, u64::MAX] {
                let set = |which| run(X86_64, PRLIMIT64, [0, which | upper, pointer]);
                assert_eq!((set(4), set(7)), (refused, ALLOW));
            }
            // Reading.
            assert_eq!(run(X86_64, PRLIMIT64, [0, 4 | upper, 0]), ALLOW);
        }
    }

    #[test]
    fn the_kernel_gets_8_bytes_for_each_step() {
        let program = program();
        assert_eq!(program.len(), 8 * steps().len());
        assert_eq!(program[..8], [0x20, 0, 0, 0, 4, 0, 0, 0]);
    }
}
