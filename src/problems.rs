//! What does not work on this machine, or protects less than it should. The user
//! of a client sees it, and a model does not.

use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::{fmt, fs};

use crate::sandbox::groups::Limits;
use crate::tools::table::Toolbox;

/// Clients take no more, and no longer ones.
const MOST: usize = 10;
const LONGEST: usize = 200;

/// Where programs of the system are looked for, and nowhere else.
const PROGRAMS: &str = "/usr/bin";

/// So many jobs have to find all of their memory at once.
pub const JOBS: usize = 4;

type Look = dyn Fn() -> Vec<String> + Send + Sync;

/// What was found when somebody looked last. Clients ask often, and looking
/// starts a sandbox.
pub struct Problems {
    look: Box<Look>,
    last: Mutex<Vec<String>>,
}

impl fmt::Debug for Problems {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        to.debug_tuple("Problems").field(&self.last).finish()
    }
}

impl Problems {
    /// Looks for the first time.
    pub fn new(look: impl Fn() -> Vec<String> + Send + Sync + 'static) -> Problems {
        Problems {
            last: Mutex::new(look()),
            look: Box::new(look),
        }
    }

    pub fn last(&self) -> Vec<String> {
        let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        last.clone()
    }

    pub fn look_again(&self) {
        let found = (self.look)();
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = found;
    }
}

/// What there is to know of a machine.
#[derive(Clone, Debug)]
pub struct Machine {
    /// Whether a program ran in a sandbox.
    pub sandbox: bool,
    /// `/proc/sys/kernel/core_pattern`, if it can be read.
    pub core_pattern: Option<String>,
    /// `/proc/sys/kernel/yama/ptrace_scope`. It is not there if Linux was built
    /// without that protection.
    pub ptrace_scope: Option<String>,
    /// For all sandboxes together.
    pub limits: Option<Limits>,
}

impl Machine {
    /// This one.
    pub fn look(sandbox: bool) -> Machine {
        let read = |path| fs::read_to_string(path).ok();
        Machine {
            sandbox,
            core_pattern: read("/proc/sys/kernel/core_pattern"),
            ptrace_scope: read("/proc/sys/kernel/yama/ptrace_scope"),
            limits: Limits::of_machine().ok(),
        }
    }

    /// The worst first, as only some of them are shown.
    pub fn problems(&self, toolboxes: &[Toolbox], is_there: impl Fn(&str) -> bool) -> Vec<String> {
        let mut all = Vec::new();
        if !self.sandbox {
            all.push("no sandbox can be made, so no program runs. The log says why".to_owned());
        }
        let pattern = self.core_pattern.as_deref();
        if pattern.is_none_or(|pattern| pattern.trim_start().starts_with('|')) {
            all.push(
                "a crash in the sandbox starts a program outside of it, by kernel.core_pattern"
                    .to_owned(),
            );
        }
        let scope = self.ptrace_scope.as_deref().unwrap_or("0");
        if scope.trim().parse().unwrap_or(0) < 1 {
            all.push(
                "a program could change the debugger that watches it: kernel.yama.ptrace_scope \
                 is not 1 or more"
                    .to_owned(),
            );
        }
        let wanted = Limits::ONE.memory * JOBS as u64;
        if let Some(limits) = self.limits.filter(|limits| limits.memory < wanted) {
            let (all_together, wanted) = (limits.memory / 1_000_000, wanted / 1_000_000);
            all.push(format!(
                "this machine is small: all programs together get {all_together} MB, and {JOBS} \
                 of them can want {wanted} MB"
            ));
        }
        if let Some(limits) = self.limits.filter(|limits| limits.processor < 100) {
            let processor = limits.processor;
            all.push(format!(
                "this machine is small: all programs together get {processor} % of a processor"
            ));
        }
        all.extend(missing(toolboxes, is_there));
        all.truncate(MOST);
        for problem in &mut all {
            if let Some((end, _)) = problem.char_indices().nth(LONGEST) {
                problem.truncate(end);
            }
        }
        all
    }
}

/// Each program that is not there, with the tools that do not work without it.
fn missing(toolboxes: &[Toolbox], is_there: impl Fn(&str) -> bool) -> Vec<String> {
    let tools = || toolboxes.iter().flat_map(|toolbox| toolbox.tools);
    let mut programs: Vec<_> = tools().flat_map(|tool| tool.needs).collect();
    programs.sort();
    programs.dedup();
    programs.retain(|program| !is_there(program));
    let all = programs.into_iter().map(|program| {
        let without = tools().filter(|tool| tool.needs.contains(program));
        let without: Vec<_> = without.map(|tool| tool.name).collect();
        let without = without.join(", ");
        format!("{program} is not installed. These do not work without it: {without}")
    });
    all.collect()
}

pub fn is_installed(program: &str) -> bool {
    Path::new(PROGRAMS).join(program).is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::table::{Answer, Tool};

    const GIGABYTE: u64 = 1_000_000_000;

    const fn tool(name: &'static str, needs: &'static [&'static str]) -> Tool {
        Tool {
            name,
            description: "For a test",
            arguments: || serde_json::json!({}),
            required: &[],
            runs: false,
            job: false,
            needs,
            seconds: 1,
            call: |_| Ok(Answer::default()),
        }
    }

    const TOOLBOXES: &[Toolbox] = &[
        Toolbox {
            name: "one",
            purpose: "For a test",
            tools: &[tool("first", &["python3"]), tool("second", &[])],
        },
        Toolbox {
            name: "two",
            purpose: "For a test",
            tools: &[tool("third", &["as", "python3"])],
        },
    ];

    fn good() -> Machine {
        Machine {
            sandbox: true,
            core_pattern: Some("core\n".into()),
            ptrace_scope: Some("1\n".into()),
            limits: Some(Limits {
                memory: 6 * GIGABYTE,
                processor: 300,
                processes: None,
            }),
        }
    }

    fn of(machine: &Machine) -> Vec<String> {
        machine.problems(TOOLBOXES, |_| true)
    }

    #[test]
    fn a_good_machine_has_none() {
        assert_eq!(of(&good()), [""; 0]);
        let strict = Machine {
            ptrace_scope: Some("2\n".into()),
            ..good()
        };
        assert_eq!(of(&strict), [""; 0]);
    }

    #[test]
    fn each_problem_is_named() {
        let limits = |memory, processor| {
            Some(Limits {
                memory,
                processor,
                processes: None,
            })
        };
        let text = |text: &str| Some(text.to_owned());
        for (machine, word) in [
            (
                Machine {
                    sandbox: false,
                    ..good()
                },
                "no sandbox",
            ),
            (
                Machine {
                    core_pattern: text("|/usr/bin/x %p\n"),
                    ..good()
                },
                "core_pattern",
            ),
            (
                Machine {
                    core_pattern: None,
                    ..good()
                },
                "core_pattern",
            ),
            (
                Machine {
                    ptrace_scope: text("0\n"),
                    ..good()
                },
                "ptrace_scope",
            ),
            (
                Machine {
                    ptrace_scope: None,
                    ..good()
                },
                "ptrace_scope",
            ),
            (
                Machine {
                    limits: limits(2 * GIGABYTE, 300),
                    ..good()
                },
                "get 2000 MB",
            ),
            (
                Machine {
                    limits: limits(6 * GIGABYTE, 75),
                    ..good()
                },
                "75 % of a processor",
            ),
        ] {
            let found = of(&machine);
            assert!(
                found.len() == 1 && found[0].contains(word),
                "{word}: {found:?}"
            );
        }
    }

    #[test]
    fn a_missing_program_is_named_with_its_tools() {
        let found = good().problems(TOOLBOXES, |program| program != "python3");
        let text = "python3 is not installed. These do not work without it: first, third";
        assert_eq!(found, [text]);
        let found = good().problems(TOOLBOXES, |_| false);
        assert!(
            found.len() == 2 && found[0].starts_with("as is not"),
            "{found:?}"
        );
    }

    #[test]
    fn there_are_not_more_than_clients_take() {
        const MANY: &[Toolbox] = &[Toolbox {
            name: "many",
            purpose: "For a test",
            tools: &[
                tool(
                    "a_tool_with_a_name_that_is_rather_long_1",
                    &["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"],
                ),
                tool("a_tool_with_a_name_that_is_rather_long_2", &["a"]),
                tool("a_tool_with_a_name_that_is_rather_long_3", &["a"]),
                tool("a_tool_with_a_name_that_is_rather_long_4", &["a"]),
                tool("a_tool_with_a_name_that_is_rather_long_5", &["a"]),
            ],
        }];
        let bad = Machine {
            sandbox: false,
            ..good()
        };
        let found = bad.problems(MANY, |_| false);
        assert_eq!(found.len(), MOST);
        assert!(found[0].contains("no sandbox"));
        assert_eq!(found[1].chars().count(), LONGEST);
    }
}
