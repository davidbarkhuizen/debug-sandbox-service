# Requirements and checks

What shows that the service does what it has to do: first [for each requirement](#the-service), then [what was tried by hand](#tried-by-hand), and then [what nobody has tried yet](#open-checks).

**How to read the tables.** A name such as `limits`: `memory_has_a_limit` is a test in `tests/limits.rs`. One with `src/` is in that file. They are the tests that show it best, and not all that there are. CI runs all of them, with those that could bring a machine down. `systemd/test.sh` runs in CI too, on a virtual machine with both units, and `setup/test.sh` when the setup changes.

**"Nothing" means that no test and no trial covers it.** Mostly that is because it is not built yet.

## The service

[The requirements](spec.md#3-requirements) have the whole text.

| | In short | Covered by | Not covered |
|---|---|---|---|
| SVC-1 | Build, run and debug with nothing but HTTP and JSON | `systemd/test.sh`: a Python program fails, is checked, repaired and tested, and runs, by `curl` alone | Nothing for building and debugging: not built yet |
| SVC-2 | A session keeps its state | Nothing: not built yet | |
| SVC-3 | Each action of the debugger is a call. A long call can be stopped | Stopping: `contexts`: `a_call_can_be_stopped`, `a_stop_can_come_before_and_after_its_call`; `run_python`: `a_client_can_end_a_program_that_ignores_all` | Nothing for the debugger: not built yet |
| SVC-4 | Each stop says where the program is, and why | Nothing: not built yet | |
| SVC-5 | No call does its work twice | `contexts`: `no_call_is_done_twice_however_connections_break`, `a_repeated_call_has_the_first_answer`, `a_repeated_call_waits_for_the_first`; after a new start `nothing_is_done_without_a_context` | |
| SVC-6 | All runs in a sandbox, or not at all | `sandbox`: all, such as `files_of_the_user_are_not_there`, `there_is_no_way_to_the_internet`, `the_environment_has_only_the_path`, `without_a_sandbox_nothing_starts`; `refused`: `refused_calls_do_not_exist`; `python`: `without_a_sandbox_nothing_runs` | |
| SVC-7 | Limits for each context and for all together, and the client is told which was reached | `limits`: all, such as `memory_has_a_limit`, `processes_have_a_limit`, `all_together_have_a_limit`, `output_has_a_limit`, `a_file_has_a_limit`; `starter`: `time_runs_out`; `files`: `a_folder_has_a_size`; `contexts`: `there_are_only_so_many_contexts`, `only_so_many_jobs_run_at_once`; `run_python`: `a_program_is_held_by_its_limits`, `much_output_ends_a_program` | Nothing for sessions: not built yet |
| SVC-8 | Nothing survives its owner | `contexts`: `a_context_is_made_once_and_ends_with_its_files`, `the_end_of_a_context_ends_its_call`, `a_context_ends_if_nobody_uses_it`; `ending`: `a_service_that_is_told_to_end_leaves_nothing`, `nothing_is_left_after_a_service_that_was_killed`; `systemd/test.sh`: both units are stopped and killed while jobs run | Nothing for sessions: not built yet. A process that the kernel cannot end: [row 3](#open-checks) |
| SVC-9 | Only with the secret, and from no web page | `interface`: `only_a_client_with_the_secret_may_use_it`, `a_host_in_the_first_line_is_no_way_around`, `many_wrong_secrets_lock_nobody_out`, `it_listens_only_on_this_machine`; `serving`: `it_takes_no_port_that_others_could_reach`; `systemd/test.sh`: another account cannot read the secret | |
| SVC-10 | The same form each time, and what was cut is marked | `src/tools/result.rs`: `each_end_has_its_words`, `output_fits_into_an_answer`; `python`: `a_call_has_up_to_100_files`; `run_python`: `much_output_ends_a_program`; `run_pytest`: `long_texts_of_failures_are_cut` | |
| SVC-11 | A missing program is named, and the rest works. Nothing is installed | `src/problems.rs`: `a_missing_program_is_named_with_its_tools`; `check_python`: `without_pyflakes_this_is_said`; `run_pytest`: `without_pytest_this_is_said` | That the other tools go on working then, and that nothing is installed: no test of its own |
| SVC-12 | No sources, input or output in the log | `serving`: `the_log_has_nothing_of_a_client`, `of_a_mistake_only_the_place_is_logged`; `systemd/test.sh`: the secret is not in the journal | The input and output of a program that ran: no test looks for them in the log |
| SVC-13 | All is there over HTTP, and the MCP adapter only translates | The tests of all tools call them over HTTP: `python`, `check_python`, `run_python`, `run_pytest` | Nothing for the adapter: not built yet |
| SVC-14 | On another machine, encrypted, and each side knows the other by certificates | `logins`: `only_a_certificate_of_the_authority_for_this_account_is_let_in`, `a_client_gets_no_shell_no_terminal_and_no_other_port`; `connect`: `a_machine_has_to_show_its_certificate`, `a_connection_that_breaks_is_made_again`; `access`: `by_ssh_a_client_has_the_new_secret_in_the_same_connection`; `systemd/test.sh`: the whole way, with two networks. [By hand](#tried-by-hand) with two computers | [Rows 5 to 7](#open-checks) |
| SVC-15 | The common interface for tool servers | `interface`: all, also against both units in `systemd/test.sh`; `contexts`: all. [By hand](#tried-by-hand) with yoke | |

## The Python tools

[The requirements](python.md#requirements) have the whole text.

| | In short | Covered by | Not covered |
|---|---|---|---|
| PY-1 | Check, run, test and debug a program of several files and folders | `python`: `files_keep_their_paths`; `run_python`: `a_program_of_several_files_runs`, `imports_are_looked_for_in_src_too`; `check_python`: `each_kind_of_mistake_is_found`; `run_pytest`: `a_program_is_repaired_by_its_tests` | Nothing for debugging: not built yet |
| PY-2 | A client needs no code for Python | `systemd/test.sh`, by `curl` alone. [By hand](#tried-by-hand) with yoke | |
| PY-3 | Checking runs nothing | `check_python`: `nothing_is_run` | |
| PY-4 | Looking calls none of the program's code | Nothing: not built yet | |
| PY-5 | Who can run code has `runs`, and says so | `python`: `it_is_said_what_the_tools_do` | The words of the descriptions: no test |
| PY-6 | Large values are cut in the sandbox | Nothing: not built yet | |
| PY-7 | After a timeout, the result says where each thread was | `run_python`: `a_timeout_says_where_it_was`, `a_program_that_ignores_the_end_of_its_time_ends`; `run_pytest`: `a_test_that_does_not_end_is_named` | |
| PY-8 | The end and the limit are found out from outside | `run_python`: `each_end_is_told`, `a_hostile_program_gains_nothing`; `starter`: `a_report_cannot_be_forged`, `the_channel_cannot_be_taken_from_the_starter` | Nothing for a debugger: not built yet |
| PY-9 | The results of finished tests are there, whatever a later one does | `run_pytest`: `a_test_that_does_not_end_is_named`, `each_kind_of_result_is_counted` | |
| PY-10 | The model can find out the packages. Nothing is installed | `run_python`: `the_packages_are_listed`; that there is no network, `sandbox`: `there_is_no_way_to_the_internet` | |
| PY-11 | No program changes what the next run sees | `run_python`: `a_run_changes_nothing_for_the_next` | |

## Tried by hand

| When | What | What came of it |
|---|---|---|
| 1 January 2027 | A restart of a machine of its own, with nobody logged in | [The service came back by itself](units.md#on-a-machine-of-its-own) |
| 1 January 2027 | Steps 1 to 6 of [the guide for the client](ssh.md), with two computers | All worked. Since then, the guide has another order in step 5, one option more in step 6, and the package of a release in place of a program built on the client |
| 1 January 2027 | A restart of the client's computer (Ubuntu 26.04 Desktop), with a key that has no passphrase | The unit that connects came back by itself: it started at login, and could use the service 2 seconds later |
| 1 January 2027 | yoke with a real model, and the service on a machine of its own, over the SSH connection: writing, checking, testing, repairing and running made-up Python programs | All ended right, also with 60 files in folders in one call, with a refusal, and with a connection that broke in the middle |
| 2 January 2027 | The package of 0.1.0 on the machine, by [the guide for a new version](setup.md#after-a-new-version) | `This machine is ready.` Writing, checking, testing, repairing and running a program worked over the connection |

## Open checks

What CI cannot show, and what nobody has tried yet. A row goes when it was tried, and what came of it goes to the document that it belongs to.

| | What | How | Needs |
|---|---|---|---|
| 1 | The limits and the ways out, as in `systemd/test.sh`, on that machine and not only on the virtual one of CI | The script refuses to run outside of CI, as it changes much. So: on the new machine before it is used, and set up anew afterwards | The machine of its own, and a decision |
| 2 | The unit of a user after a restart, with lingering | `sudo loginctl enable-linger`, a restart, `systemctl --user status debug-sandbox-service` | A computer where that may be tried |
| 3 | A process that the kernel cannot end: it must hold up nobody | Only imitated until now, by a group that cannot be deleted. A real one needs a disk or a network folder that does not answer | The machine of its own |
| 4 | Why `a_crash_starts_no_handler` failed once in CI | It has not come back. If it does: its message, and the journal | CI |
| 5 | The unit that connects gets at a key with a passphrase, after the computer was started | `systemctl --user status 'debug-sandbox-connect@*'` before and after `ssh-add`. With the agent of GNOME, whether a window asks for the passphrase, and whether that comes back | The client's own computer |
| 6 | `connect` after the client has slept | Let it sleep for some minutes. The file for clients has to be right within a minute | The same, and the machine |
| 7 | A certificate is renewed, and a client is revoked, on the machine | [As the guide says](ssh.md#later). A new certificate has to count at the next connection, and a revoked key must not get in | The same, and the authorities |
| 8 | Setting up by [the guide](setup.md) alone, both ways | Somebody who has not built this follows it, and writes down what is unclear | One computer, and then two |
