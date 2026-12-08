"""Check the bounded retained commercial rehearsal facts without a live service."""

import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def read(name):
    return json.loads((ROOT / name).read_text())


before, after = read("before-renewal.json"), read("after-renewal.json")
for table in ("plan_periods", "plan_accounting_periods", "plan_accounting_effects"):
    assert all(row in after[table] for row in before[table]), table
renewal, expiry = [row["planId"] for row in read("prepared.json")["plans"]]
old = next(row for row in before["plan_periods"] if row["customer_plan_id"] == renewal)
renewed = [row for row in after["plan_periods"] if row["customer_plan_id"] == renewal]
assert len(renewed) == 2
new = next(row for row in renewed if row["period_index"] == 1)
assert new["period_start"] == old["period_end"] and new["quota_minor"] == 7_000_000
assert len([row for row in after["plan_periods"] if row["customer_plan_id"] == expiry]) == 1
for name, delta in (("payment-results.json", 10_000_000), ("refund-results.json", -10_000_000), ("renewal-results.json", 0)):
    result = read(name)
    assert result["statuses"] == [200, 200]
    assert result["after"]["availableMinor"] - result["before"]["availableMinor"] == delta
    assert result["afterOrder"]["status"] == "fulfilled"
monthly = read("monthly-results.json")
statement = monthly["statement"]["statement"]
assert statement["status"] == "finalized" and statement["paymentStatus"] == "paid"
assert statement["totalMinor"] == 101_000_000
assert statement["creditDrawnMinor"] == statement["paidMinor"] == 1_000_192
assert statement["outstandingMinor"] == monthly["credit"]["creditUsedMinor"] == 0
reconciliation = read("reconciliation-results.json")
run = reconciliation["run"]
assert run["expectedTotals"] == run["actualTotals"]
assert run["coverage"]["complete"]
assert run["coverage"]["sources"] == run["coverage"]["verifiedSources"] == 71
assert run["coverage"]["entries"] == run["coverage"]["verifiedEntries"] == 77
assert len(reconciliation["exceptions"]) == 3
assert all(row["kind"] == "missing_cost" for row in reconciliation["exceptions"])
assert read("authority-results.json") == {"supportStaffRead": 403, "revocation": 200, "currentSessionAfterRevoke": 403}
print("Retained authority, payment, plan, monthly credit and scoped reconciliation checks passed.")
