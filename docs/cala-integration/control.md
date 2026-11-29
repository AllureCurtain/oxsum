# Cala screening control

This branch starts at complete main `59a878ed00555e78f76fa9a4061e4b1348971f28`
and retains its accepted durable financial closure. It adds observation-only
phase/pool timing and the matched `cala_integration` load generator. No ledger,
policy, recovery window or financial proof capability changes are included.

The control uses 1,000 funded customers with 10 keys each and checks every
accepted charge plus the complete canonical ledger prefix, including opening
funding, all account/layer totals and the Merkle root. Observers open existing
wallets without provisioning. The provider, schedule, request/body generation,
client deadline, resources and production hold timeout match the Cala candidate.
The independently versioned proof encodings differ; required claims do not.

Only newly named `oxsum_cala_control_*` databases are created. There is no reset
or deletion command. Run the candidate's external `scripts/cala-guard.py` with
an explicit output directory and finite wall bound. The P4 manifest pins the
binary and harness hashes, workload and resource envelope before measurement.
This control is evidence for issue #1274, not a deployable product change.
