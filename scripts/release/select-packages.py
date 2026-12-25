"""Decides which packages a release gets, and says why the others are missing.

A release goes out with the packages whose build succeeded. For each other one
the notes give the reason, as GitHub recorded it for the job.

Usage: select-packages.py NOTICE_FILE
Needs gh with GH_TOKEN, and GITHUB_REPOSITORY, GITHUB_RUN_ID, GITHUB_OUTPUT.
NOTICE_FILE gets the text for the notes; it stays empty when nothing is missing.
"""

import json
import os
import subprocess
import sys
from pathlib import Path

# The artifact of each build, and how the name of its job begins.
PACKAGES = {
    "linux-x64": "Linux x64",
    "windows-x64": "Windows x64",
    "macos-arm64": "macOS arm64",
    "macos-x64": "macOS x64",
}
# What GitHub writes when a job ends for a reason outside of its steps.
MACHINE_PROBLEMS = {
    "was not acquired by Runner": "GitHub had no free machine for the build.",
    "lost communication with the server": "GitHub lost contact with the machine during the build.",
    "exceeded the maximum execution time": "The build ran into its time limit.",
}


def api(path):
    url = f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"
    result = subprocess.run(["gh", "api", url], capture_output=True, text=True, check=True)
    return json.loads(result.stdout)


def reason(job):
    try:
        messages = [note["message"] or "" for note in api(f"check-runs/{job['id']}/annotations")]
    except (subprocess.CalledProcessError, ValueError) as error:
        # The release does not depend on knowing the reason.
        print(f"::warning::Could not read why {job['name']} ended: {error}")
        messages = []
    for text, explanation in MACHINE_PROBLEMS.items():
        if any(text in message for message in messages):
            return explanation
    for step in job.get("steps") or []:
        if step["conclusion"] == "failure":
            return f"The build failed in the step “{step['name']}”."
    if job["conclusion"] == "cancelled":
        return "The build was cancelled."
    return "The build failed."


def main():
    jobs = api(f"actions/runs/{os.environ['GITHUB_RUN_ID']}/jobs?per_page=100")["jobs"]
    present, missing = [], []
    for package, name in PACKAGES.items():
        found = [job for job in jobs if job["name"].startswith(name)]
        if len(found) != 1:
            sys.exit(f"::error::Expected one job for {name}, found {len(found)}.")
        if found[0]["conclusion"] == "success":
            present.append(package)
        else:
            why = reason(found[0])
            missing.append((name, why))
            print(f"::warning::The release goes out without {name}. {why}")
    if not present:
        sys.exit("::error::No package was built; nothing is published.")

    notice = ""
    if missing:
        lines = [f"> - **{name}:** {why}" for name, why in missing]
        notice = "\n".join(["> [!WARNING]", "> Some packages are missing from this release:", *lines, "", ""])
    Path(sys.argv[1]).write_text(notice, encoding="utf-8")
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        output.write(f"present={' '.join(present)}\n")


main()
