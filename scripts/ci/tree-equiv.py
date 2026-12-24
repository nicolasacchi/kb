#!/usr/bin/env python3
"""Tree-equivalence promotion decision (BPH-A5).

A squash-merge to main whose exact git tree already passed the full `ci`
workflow on its pull request may be imaged at once, without waiting for main's
own (long-queued) ci run. This script holds the DECISION as a pure function
(`decide`) over plain data, and a thin `gather` that fetches that data from the
GitHub API and git. Promotion is for deploy speed only: release.yml's verify-ci
still requires main's own green push run.

Facts the rule rests on (verified against the Actions API):
  * a pull_request run's `head_sha` is the PR HEAD commit, NOT the merge commit
    the run tested; the tested merge is `merge(pull_requests[].base.sha, head)`;
  * so the tested tree is recomputed with `git merge-tree --write-tree base head`
    and compared with `git rev-parse <main sha>^{tree}`;
  * GitHub EMPTIES a run's `pull_requests` once its PR is merged or closed, and
    this script only ever runs after the merge. `run_pull_requests` then falls
    back to the PR itself: its `base.sha` is the base its last ci run merged
    with (seen on #736: run "Merge 82d499d0 into a44500ac", PR base.sha
    a44500ac, unchanged while main moved on). Same snapshot caveat as before:
    a newer tested base gives a tree mismatch, a safe "no".

Any doubt -> no promotion (the normal green-push path still images the commit).

  tree-equiv.py decide FILE.json        print the decision JSON (pure)
  tree-equiv.py gather REPO SHA         fetch inputs, print the decision JSON
  tree-equiv.py --self-test
"""
import json
import subprocess
import sys


def decide(d):
    """d: {sha, main_tree, prs:[...], runs:[...], tested_trees:{run_id: tree}}.

    prs   : [{number, merged_at, merge_commit_sha, base_ref, head_sha}]
    runs  : [{id, event, status, conclusion, head_sha, created_at,
              pull_requests:[{number, base_sha, head_sha}]}]
    Returns {promote, reason, pr, run, label}.
    """
    def no(reason):
        return {"promote": False, "reason": reason, "pr": None, "run": None, "label": ""}

    sha, tree = d.get("sha") or "", d.get("main_tree") or ""
    if not sha or not tree:
        return no("missing sha or main tree")
    prs = [p for p in d.get("prs") or []
           if p.get("merged_at") and p.get("merge_commit_sha") == sha
           and p.get("base_ref") == "main"]
    if len(prs) != 1:
        return no(f"expected exactly one merged PR for this commit, found {len(prs)}")
    pr = prs[0]
    cands = []
    for r in d.get("runs") or []:
        if r.get("event") != "pull_request" or r.get("status") != "completed":
            continue
        if r.get("conclusion") != "success":
            continue
        # A run older than the PR head (a later push) is stale by definition.
        if not pr.get("head_sha") or r.get("head_sha") != pr["head_sha"]:
            continue
        if not any(p.get("number") == pr["number"] and p.get("head_sha") == pr["head_sha"]
                   for p in r.get("pull_requests") or []):
            continue
        cands.append(r)
    if not cands:
        return no("no successful pull_request ci run for the PR's final head")
    # Last successful run first (ISO-8601 UTC sorts lexically).
    cands.sort(key=lambda r: (r.get("created_at") or "", r.get("id") or 0), reverse=True)
    run = cands[0]
    tested = (d.get("tested_trees") or {}).get(str(run["id"]))
    if not tested:
        return no(f"tested tree of run {run['id']} unknown (merge conflict or unfetchable)")
    if tested != tree:
        return no(f"tree mismatch: main {tree[:12]} vs tested {tested[:12]}")
    return {"promote": True, "reason": "tree equal", "pr": pr["number"], "run": run["id"],
            "label": f"tree-equivalence from PR #{pr['number']} run {run['id']}"}


def run_pull_requests(run, pr, repo):
    """The run's PRs as decide() wants them. When GitHub has emptied the list (PR merged or
    closed), use the PR itself, but only for a run of this repo's own branch of that PR."""
    listed = [{"number": p["number"], "base_sha": p["base"]["sha"], "head_sha": p["head"]["sha"]}
              for p in run.get("pull_requests") or []]
    if listed:
        return listed
    same_repo = ((run.get("head_repository") or {}).get("full_name") == repo
                 and pr.get("head_repo") == repo)
    if same_repo and run.get("head_branch") and run.get("head_branch") == pr.get("head_ref") \
            and run.get("head_sha") == pr.get("head_sha") and pr.get("base_sha"):
        return [{"number": pr["number"], "base_sha": pr["base_sha"], "head_sha": pr["head_sha"]}]
    return []


def _sh(*a, check=True):
    return subprocess.run(a, check=check, capture_output=True, text=True).stdout.strip()


def _api(path):
    return json.loads(_sh("gh", "api", "--paginate", "--slurp", path))


def gather(repo, sha):
    raw = _api(f"repos/{repo}/commits/{sha}/pulls")
    prs = [{"number": p["number"], "merged_at": p.get("merged_at"),
            "merge_commit_sha": p.get("merge_commit_sha"), "base_ref": p["base"]["ref"],
            "base_sha": p["base"]["sha"], "head_sha": p["head"]["sha"],
            "head_ref": p["head"]["ref"],
            "head_repo": (p["head"].get("repo") or {}).get("full_name")}
           for page in raw for p in page]
    runs, tested = [], {}
    main_tree = _sh("git", "rev-parse", f"{sha}^{{tree}}")
    for pr in prs:
        if not pr["merged_at"] or pr["merge_commit_sha"] != sha:
            continue
        pages = _api(f"repos/{repo}/actions/workflows/ci.yml/runs?event=pull_request"
                     f"&status=success&head_sha={pr['head_sha']}&per_page=100")
        for page in pages:
            for r in page.get("workflow_runs", []):
                runs.append({"id": r["id"], "event": r["event"], "status": r["status"],
                             "conclusion": r["conclusion"], "head_sha": r["head_sha"],
                             "created_at": r["created_at"],
                             "pull_requests": run_pull_requests(r, pr, repo)})
    # Recompute only the newest candidate's tested tree (decide() picks it).
    runs.sort(key=lambda r: (r["created_at"], r["id"]), reverse=True)
    for r in runs[:1]:
        for p in r["pull_requests"]:
            subprocess.run(["git", "fetch", "-q", "origin", p["base_sha"], p["head_sha"]], check=False)
            m = subprocess.run(["git", "merge-tree", "--write-tree", p["base_sha"], p["head_sha"]],
                               capture_output=True, text=True)
            if m.returncode == 0 and m.stdout.strip():
                tested[str(r["id"])] = m.stdout.split()[0]
    return decide({"sha": sha, "main_tree": main_tree, "prs": prs, "runs": runs,
                   "tested_trees": tested})


def _self_test():
    sha, T = "a" * 40, "t" * 40
    pr = {"number": 7, "merged_at": "2026-12-23T10:00:00Z", "merge_commit_sha": sha,
          "base_ref": "main", "head_sha": "h" * 40}

    def run(i, **kw):
        r = {"id": i, "event": "pull_request", "status": "completed", "conclusion": "success",
             "head_sha": "h" * 40, "created_at": f"2026-12-23T0{i}:00:00Z",
             "pull_requests": [{"number": 7, "base_sha": "b" * 40, "head_sha": "h" * 40}]}
        r.update(kw)
        return r

    def case(name, want, **over):
        d = {"sha": sha, "main_tree": T, "prs": [pr], "runs": [run(1)], "tested_trees": {"1": T}}
        d.update(over)
        got = decide(d)
        assert got["promote"] is want, f"{name}: {got}"
        return got

    ok = case("equal", True)
    assert ok["pr"] == 7 and ok["run"] == 1 and "PR #7 run 1" in ok["label"], ok
    case("tree mismatch", False, tested_trees={"1": "x" * 40})
    case("tested tree unknown", False, tested_trees={})
    case("no PR", False, prs=[])
    case("two PRs", False, prs=[pr, dict(pr, number=8)])
    case("not merged", False, prs=[dict(pr, merged_at=None)])
    case("merge sha differs", False, prs=[dict(pr, merge_commit_sha="c" * 40)])
    case("base not main", False, prs=[dict(pr, base_ref="dev")])
    case("no run", False, runs=[])
    case("run failed", False, runs=[run(1, conclusion="failure")])
    case("run cancelled", False, runs=[run(1, conclusion="cancelled")])
    case("run in progress", False, runs=[run(1, status="in_progress", conclusion=None)])
    case("run older than PR head", False, runs=[run(1, head_sha="o" * 40)])
    case("push run is not a PR run", False, runs=[run(1, event="push")])
    case("run of another PR", False, runs=[run(1, pull_requests=[
        {"number": 9, "base_sha": "b" * 40, "head_sha": "h" * 40}])])
    case("run lists no PR (fork/unknown)", False, runs=[run(1, pull_requests=[])])
    case("missing main tree", False, main_tree="")
    # Newest successful run wins: an older equal run does not rescue a newer mismatch.
    case("newest run mismatch", False, runs=[run(1), run(2)], tested_trees={"1": T, "2": "x" * 40})
    got = case("newest run equal", True, runs=[run(1), run(2)], tested_trees={"1": "x" * 40, "2": T})
    assert got["run"] == 2, got
    # run_pull_requests: GitHub empties a run's pull_requests after the merge (#736).
    gpr = {"number": 7, "base_sha": "b" * 40, "head_sha": "h" * 40, "head_ref": "feat/x",
           "head_repo": "o/r"}
    graw = {"pull_requests": [], "head_branch": "feat/x", "head_sha": "h" * 40,
            "head_repository": {"full_name": "o/r"}}
    want = [{"number": 7, "base_sha": "b" * 40, "head_sha": "h" * 40}]
    assert run_pull_requests(graw, gpr, "o/r") == want
    listed = dict(graw, pull_requests=[{"number": 7, "base": {"sha": "c" * 40}, "head": {"sha": "h" * 40}}])
    assert run_pull_requests(listed, gpr, "o/r")[0]["base_sha"] == "c" * 40, "a listed PR wins"
    assert run_pull_requests(dict(graw, head_repository={"full_name": "fork/r"}), gpr, "o/r") == []
    assert run_pull_requests(graw, dict(gpr, head_repo="fork/r"), "o/r") == []
    assert run_pull_requests(dict(graw, head_branch="other"), gpr, "o/r") == []
    assert run_pull_requests(dict(graw, head_sha="o" * 40), gpr, "o/r") == []
    assert run_pull_requests(graw, dict(gpr, base_sha=None), "o/r") == []
    # End to end through decide(): the fallback list makes the merged PR's run a candidate.
    got = case("emptied list, PR fallback", True,
               runs=[run(1, pull_requests=run_pull_requests(graw, gpr, "o/r"))])
    assert got["run"] == 1, got
    print("tree-equiv self-test: ok")


if __name__ == "__main__":
    a = sys.argv[1:]
    if a == ["--self-test"]:
        _self_test()
    elif len(a) == 2 and a[0] == "decide":
        print(json.dumps(decide(json.load(open(a[1])))))
    elif len(a) == 3 and a[0] == "gather":
        print(json.dumps(gather(a[1], a[2])))
    else:
        sys.exit(__doc__)
