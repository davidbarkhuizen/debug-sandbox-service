# Checks that are still open

What CI cannot show, and what nobody has tried yet. A row goes when it was tried, and what came of it goes to the document that it belongs to.

| | What | How | Needs |
|---|---|---|---|
| 1 | The unit of the system starts after a restart, with nobody logged in | `sudo reboot`. Then, by SSH: `systemctl status debug-sandbox-service`, and `sudo setup/check.sh` | The machine of its own |
| 2 | The firewall is there before the service, also after a restart | `systemd-analyze critical-chain debug-sandbox-service.service` | The same |
| 3 | The limits and the ways out, as in `systemd/test.sh`, on that machine and not only on the virtual one of CI | The script refuses to run outside of CI, as it changes much. So: on the new machine before it is used, and set up anew afterwards | The same, and a decision |
| 4 | The unit of a user after a restart, with lingering | `sudo loginctl enable-linger`, a restart, `systemctl --user status debug-sandbox-service` | A computer where that may be tried |
| 5 | A process that the kernel cannot end: it must hold up nobody | Only imitated until now, by a group that cannot be deleted. A real one needs a disk or a network folder that does not answer | The machine of its own |
| 6 | Why `a_crash_starts_no_handler` failed once in CI | It has not come back. If it does: its message, and the journal | CI |
| 7 | The unit that connects gets at a key with a passphrase, after the computer was started | `systemctl --user status 'debug-sandbox-connect@*'` before and after `ssh-add`. With the agent of GNOME, whether a window asks for the passphrase, and whether that comes back | The client's own computer |
| 8 | `connect` after the client has slept | Let it sleep for some minutes. The file for clients has to be right within a minute | The same, and the machine |
| 9 | A certificate is renewed, and a client is revoked, on the machine | [As the guide says](ssh.md#later). A new certificate has to count at the next connection, and a revoked key must not get in | The same, and the authorities |
