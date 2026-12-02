#!/usr/bin/env python3
"""Compare authenticated gateway calls on four profiles with deterministic local suppliers."""

import argparse
import json
import math
import os
from pathlib import Path
import platform
import re
import subprocess

import agentgateway

ROOT = agentgateway.ROOT
PROFILES = ["native", "rig", "agentgateway", "combined"]
CASES = {
    "gateway": """
        a_whole_answer_is_charged_from_upstreams_usage a_streamed_turn_charges_the_usage_of_its_last_chunk
        a_streamed_answer_reports_its_charge_in_a_trailer a_retried_turn_replays_its_answer_without_running_again
        a_streamed_turn_replays_its_settled_receipt an_anthropic_turn_freezes_then_settles_against_its_usage
        an_anthropic_stream_merges_the_usage_reports an_anthropic_refusal_answers_in_anthropics_shape
        a_gemini_turn_freezes_then_settles_against_its_usage a_gemini_stream_ends_on_the_finish_reason
        a_gemini_answer_without_usage_settles_estimated a_responses_turn_freezes_then_settles_against_its_usage
        a_responses_stream_settles_on_the_completed_event a_responses_media_part_is_refused_before_upstream
        an_embeddings_turn_bills_the_reported_input a_retried_embeddings_turn_replays_its_answer
        a_rerank_turn_bills_query_and_documents_together a_rerank_turn_fails_over_to_the_answering_route
        a_refused_credential_fails_over_inside_the_pool failover_and_a_bounded_retry_after_recover_the_turn
        an_alias_serves_the_channels_upstream_model the_model_list_is_what_this_deployment_serves
        a_freeze_beyond_the_balance_is_refused_before_upstream_is_contacted""",
    "serving": """
        every_surface_produces_an_operation_and_settles a_cache_hit_records_cache_reuse_and_no_upstream_call
        the_messages_surface_produces_an_operation the_gemini_surface_produces_an_operation
        a_prebyte_refusal_retries_under_one_operation a_missing_usage_report_records_an_estimate_basis""",
    "fallbacks": """
        a_failed_model_falls_back_to_the_next a_mandate_denied_fallback_is_skipped_not_served
        a_chain_walks_its_models_in_order a_fallback_alias_cannot_widen_the_keys_model_grant""",
    "tasks": """
        submit_freezes_and_relays poll_to_succeeded_settles poll_to_failed_releases cancel_releases_and_tells_upstream
        submit_contract_break_releases_hold_but_keeps_claim task_poll_and_cancel_retain_submission_endpoint_after_channel_repoint
        sibling_key_cannot_poll_cancel_or_replay_a_task task_lost_commit_acknowledgement_confirms_without_another_provider_cancel""",
    "operations": """
        provider_policy_gateway_preserves_receipt_requests_replay_and_single_attempt
        provider_policy_missing_usage_closes_unknown_and_dispatch_failure_keeps_replay
        whole_success_requires_durable_financial_closure stream_success_requires_durable_usage_evidence
        stream_success_requires_durable_financial_closure charge_receipt_is_durable_scoped_and_customer_safe""",
}
NAMES = sorted(
    f"{module}::{case}" for module, cases in CASES.items() for case in cases.split()
)
LATENCY = "gateway::comparison_latency"


def run(profile, names, directory, label, latency=False):
    expression = " | ".join(f"test(={name})" for name in names)
    command = [
        "cargo",
        "nextest",
        "run",
        "--locked",
        "-p",
        "oxsum-server",
        "--test",
        "server",
        "--test-threads",
        "1" if latency else "3",
        "--no-fail-fast",
        "-E",
        expression,
    ]
    if latency:
        command += ["--run-ignored", "only", "--success-output", "immediate"]
    outfile = directory / f"{profile}-{label}.log"
    env = os.environ | {"OXSUM_COMPARISON_CASE": profile, "CARGO_TERM_COLOR": "never"}
    with outfile.open("x") as log:
        result = subprocess.run(
            command, cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT
        )
    transcript = outfile.read_text()
    passed = sorted(
        re.findall(
            r"PASS\s+\[[^\]]+\]\s+\(.*?\) oxsum-server::server (\S+)", transcript
        )
    )
    if result.returncode or passed != sorted(names):
        raise SystemExit(
            f"{profile}: check {outfile}. Missing passes: {sorted(set(names) - set(passed))}"
        )
    print(f"{profile}: {len(passed)} passed ({label})", flush=True)
    if latency:
        samples = [
            json.loads(row)
            for row in re.findall(r"comparison_samples (\{.*\})", transcript)
        ]
        if (
            len(samples) != 2
            or {s["stream"] for s in samples} != {False, True}
            or any(len(s["us"]) != 10 for s in samples)
        ):
            raise SystemExit(f"Incomplete timings in {outfile}")
        return samples
    return passed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=["conformance", "latency", "capacity", "all"])
    parser.add_argument(
        "--output",
        type=Path,
        required=True,
        help="new directory for the report and run logs",
    )
    parser.add_argument("--binary", type=Path)
    args = parser.parse_args()
    if not os.environ.get("DATABASE_URL"):
        parser.error("DATABASE_URL must name the development PostgreSQL cluster")
    common = Path(
        subprocess.check_output(
            ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"],
            cwd=ROOT,
            text=True,
        ).strip()
    ).parent
    binary = agentgateway.binary_path(
        args.binary or common / ".worktrees/agentgateway-tools/agentgateway"
    )
    os.environ["OXSUM_AGENTGATEWAY_BIN"] = str(binary)
    args.output.mkdir(parents=True, exist_ok=False)
    report = {
        "revision": subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True
        ).strip(),
        "worktree_dirty": bool(
            subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT)
        ),
        "system": platform.platform(),
        "proxy": agentgateway.PIN["version"],
        "rig": "0.47.1",
        "profiles": {},
    }
    for profile in PROFILES:
        report["profiles"][profile] = {}
        if args.phase in ["all", "conformance"]:
            report["profiles"][profile]["passed"] = run(
                profile, NAMES, args.output, "conformance"
            )
    if args.phase in ["all", "capacity"]:
        for profile in PROFILES:
            outfile = args.output / f"{profile}-capacity.json"
            env = os.environ | {
                "OXSUM_COMPARISON_CASE": profile,
                "SOAK_REPORT": str(outfile.resolve()),
            }
            with (args.output / f"{profile}-capacity.log").open("x") as log:
                subprocess.run(
                    ["bash", "scripts/soak.sh"],
                    cwd=ROOT,
                    env=env,
                    stdout=log,
                    stderr=subprocess.STDOUT,
                    check=True,
                )
            report["profiles"][profile]["capacity"] = json.loads(outfile.read_text())
            print(f"{profile}: capacity oracle passed", flush=True)
    if args.phase in ["all", "latency"]:
        for round_id in range(5):
            for profile in PROFILES[round_id % 4 :] + PROFILES[: round_id % 4]:
                samples = run(
                    profile, [LATENCY], args.output, f"round-{round_id + 1}", True
                )
                report["profiles"][profile].setdefault("rounds", []).append(samples)
        for data in report["profiles"].values():
            data["body_complete_us"] = {}
            for stream in [False, True]:
                values = sorted(
                    x
                    for rows in data["rounds"]
                    for row in rows
                    if row["stream"] == stream
                    for x in row["us"]
                )
                data["body_complete_us"]["sse" if stream else "whole"] = {
                    f"p{p}": values[math.ceil(len(values) * p / 100) - 1]
                    for p in [50, 95, 99]
                }
    (args.output / "summary.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
