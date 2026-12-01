#!/usr/bin/env python3
"""Negative fixtures for release acceptance; no GitHub credentials required."""
import copy
import importlib.util
from pathlib import Path
import re
import unittest

spec = importlib.util.spec_from_file_location("candidate_ci", Path(__file__).with_name("check-candidate-ci.py"))
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)
SHA = "a" * 40


class CandidateCiTests(unittest.TestCase):
    def setUp(self):
        self.run = dict(head_sha=SHA, head_branch="main", event="push", status="completed", conclusion="success")
        self.jobs = [dict(name=name, status="completed", conclusion="success",
                          steps=[dict(name=step, conclusion="success") for step in gate.REQUIRED_STEPS[name]])
                     for name in sorted(gate.REQUIRED_JOBS) if not name.startswith("test-shard (")]
        # Model the actual workflow independently of the validator constants.
        self.jobs.extend(dict(name=f"test-shard ({i}/4)", status="completed", conclusion="success",
                              steps=[dict(name=f"Run the workspace test suites (shard {i}/4)",
                                          conclusion="success")]) for i in range(1, 5))
        self.extras = next(j for j in self.jobs if j["name"] == "test-extras")
        self.extras["steps"] = [dict(name=name, conclusion="success")
                                for name in (gate.ENGINE_STEP, gate.SHARED_STEP)]

    def test_executed_full_run_passes(self):
        self.assertIsNone(gate.validate(self.run, self.jobs, SHA))

    def test_wrong_sha_branch_or_event_fails(self):
        for key, value in (("head_sha", "b" * 40), ("head_branch", "feature"), ("event", "pull_request")):
            with self.subTest(key=key):
                self.assertIsNotNone(gate.validate(self.run | {key: value}, self.jobs, SHA))

    def test_failed_or_running_run_fails(self):
        for change in ({"conclusion": "failure"}, {"status": "in_progress"}):
            self.assertIsNotNone(gate.validate(self.run | change, self.jobs, SHA))

    def test_missing_failed_or_skipped_shard_fails(self):
        for shard in range(1, 5):
            name = f"test-shard ({shard}/4)"
            for conclusion in ("failure", "skipped", "cancelled", None):
                with self.subTest(shard=shard, conclusion=conclusion):
                    jobs = copy.deepcopy(self.jobs)
                    next(j for j in jobs if j["name"] == name)["conclusion"] = conclusion
                    self.assertIsNotNone(gate.validate(self.run, jobs, SHA))
            self.assertIsNotNone(gate.validate(self.run, [j for j in self.jobs if j["name"] != name], SHA))

    def test_stale_three_shard_run_fails(self):
        jobs = copy.deepcopy([j for j in self.jobs if j["name"] != "test-shard (4/4)"])
        for job in jobs:
            job["name"] = job["name"].replace("/4)", "/3)")
            for step in job["steps"]:
                step["name"] = step["name"].replace("/4)", "/3)")
        self.assertIsNotNone(gate.validate(self.run, jobs, SHA))

    def test_required_shards_match_workflow_matrix_and_steps(self):
        workflow = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text()
        job = re.search(r"^  test-shard:\n(.*?)(?=^  \S|\Z)", workflow, re.MULTILINE | re.DOTALL)
        self.assertIsNotNone(job)
        block = job.group(1)
        matrix = re.search(r"shard: \[([0-9, ]+)\]", block)
        self.assertIsNotNone(matrix)
        shards = [int(value) for value in matrix.group(1).split(",")]
        partition = re.search(r"--partition count:\$\{\{ matrix.shard \}\}/(\d+)", block)
        self.assertIsNotNone(partition)
        self.assertEqual(shards, list(range(1, int(partition.group(1)) + 1)))
        name = re.search(r"^    name: (test-shard .+)$", block, re.MULTILINE)
        step = re.search(r"- name: (Run the workspace test suites .+)", block)
        self.assertIsNotNone(name)
        self.assertIsNotNone(step)
        expected = {name.group(1).replace("${{ matrix.shard }}", str(i)):
                    {step.group(1).replace("${{ matrix.shard }}", str(i))} for i in shards}
        actual = {name: steps for name, steps in gate.REQUIRED_STEPS.items()
                  if name.startswith("test-shard (")}
        self.assertEqual(actual, expected)
        self.assertEqual({name for name in gate.REQUIRED_JOBS if name.startswith("test-shard (")}, set(expected))

    def test_green_extras_cannot_hide_skipped_conformance(self):
        self.extras["steps"][0]["conclusion"] = "skipped"
        self.assertIsNotNone(gate.validate(self.run, self.jobs, SHA))

    def test_green_job_with_skipped_build_or_tests_fails(self):
        for job_name in gate.REQUIRED_STEPS:
            with self.subTest(job=job_name):
                jobs = copy.deepcopy(self.jobs)
                next(j for j in jobs if j["name"] == job_name)["steps"][0]["conclusion"] = "skipped"
                self.assertIsNotNone(gate.validate(self.run, jobs, SHA))

    def test_missing_or_failed_shared_suites_fail(self):
        self.extras["steps"][1]["conclusion"] = "failure"
        self.assertIsNotNone(gate.validate(self.run, self.jobs, SHA))
        self.extras["steps"] = []
        self.assertIsNotNone(gate.validate(self.run, self.jobs, SHA))


if __name__ == "__main__":
    unittest.main()
