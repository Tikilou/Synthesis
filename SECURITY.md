# Dependency security and scope

Synthesis is an experimental desktop application. Use trusted local files
and keep the operating system and audio/graphics libraries up to date.

For the 2026.12.4 updated candidate, cargo-audit 0.23.0 was run against
RustSec advisory database commit
`5cbfe494a310f0527586e8caed26224659dc12c5` (4 December 2026).
The initial audit identified six ZIP advisories. ZIP was upgraded to
9.0.5 and MXL import now validates archive header consistency and reads
only regular container and score members, without extracting to disk.
AES and other unnecessary compression backends remain disabled.
A withdrawn registry version of pin-project-lite was also replaced.

The final audit reported zero known vulnerabilities and zero warnings
across the 126 packages in Cargo.lock (124 registry dependencies).
This is a dated Rust dependency scan, not an assurance of absence of
all vulnerabilities. System libraries, drivers, firmware and the bundled
Debian runtime require separate security maintenance.

To repeat with a current RustSec database, install cargo-audit separately
and run `cargo audit` from the workspace root.
