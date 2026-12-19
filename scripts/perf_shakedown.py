#!/usr/bin/env python3
"""Live-only performance shake-down harness for yt-rust-mcp.

NOT run by `cargo test`. Requires a real YouTube API key and a running
container (HTTP transport, e.g. `docker run ... --http --bind 0.0.0.0:8087`
with `--env-file .env`). The operator restarts the container with a fresh
volume between modes; the script enforces the rest (cold guards, warm
cached checks). Raw output may contain discovered IDs for local
reproduction only -- never copy IDs, queries, keys, or response bodies
into docs/PERFORMANCE.md, logs, or PRs.

Usage:
    python3 scripts/perf_shakedown.py --mode cold
    python3 scripts/perf_shakedown.py --mode warm
    python3 scripts/perf_shakedown.py --mode concurrent --concurrency 8 --n 20
    python3 scripts/perf_shakedown.py --discover-only
"""

import argparse
import json
import statistics
import subprocess
import sys
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from pathlib import Path

PROTOCOL_VERSION = "2025-06-18"
REQUEST_TIMEOUT_S = 120


def git_sha():
    try:
        out = subprocess.run(
            ["git", "rev-parse", "--short", "HEAD"],
            cwd=Path(__file__).resolve().parents[1],
            capture_output=True,
            text=True,
            timeout=10,
        )
        sha = out.stdout.strip()
        return sha if out.returncode == 0 and sha else "unknown"
    except Exception:
        return "unknown"


def parse_sse_or_json(body: str):
    """Parse direct JSON or SSE; return the last parseable `data:` JSON-RPC."""
    text = body.strip()
    if text.startswith("{"):
        return json.loads(text)
    last = None
    for line in text.splitlines():
        line = line.strip()
        if not line.startswith("data:"):
            continue
        payload = line[len("data:"):].strip()
        if not payload:
            continue
        try:
            last = json.loads(payload)
        except json.JSONDecodeError:
            continue
    if last is not None:
        return last
    raise ValueError("no parseable JSON or SSE data: line in response")


class Client:
    """One MCP session over Streamable HTTP. Not thread-safe: one per worker."""

    def __init__(self, base_url: str):
        self.base_url = base_url.rstrip("/")
        self.session_id = None
        self._next_id = 1

    def _post(self, payload, include_session=True):
        body = json.dumps(payload).encode()
        headers = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
        }
        if include_session and self.session_id:
            headers["Mcp-Session-Id"] = self.session_id
        req = urllib.request.Request(
            self.base_url + "/mcp", data=body, headers=headers, method="POST"
        )
        try:
            with urllib.request.urlopen(req, timeout=REQUEST_TIMEOUT_S) as resp:
                session = resp.headers.get("mcp-session-id")
                if session:
                    self.session_id = session
                raw = resp.read().decode("utf-8", "replace")
                return resp.status, raw
        except urllib.error.HTTPError as e:
            raw = e.read().decode("utf-8", "replace")
            session = e.headers.get("mcp-session-id") if e.headers else None
            if session:
                self.session_id = session
            return e.code, raw

    def initialize(self):
        payload = {
            "jsonrpc": "2.0",
            "id": self._next_id,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "perf-shakedown", "version": "0"},
            },
        }
        self._next_id += 1
        status, raw = self._post(payload, include_session=False)
        if status != 200:
            raise RuntimeError(f"initialize failed: HTTP {status}")
        resp = parse_sse_or_json(raw)
        if "error" in resp:
            raise RuntimeError(f"initialize error: {resp['error']}")
        try:
            status, _ = self._post(
                {
                    "jsonrpc": "2.0",
                    "method": "notifications/initialized",
                    "params": {},
                }
            )
        except Exception:
            pass  # best effort; tools/call still carries the session id
        return resp

    def call_tool(self, name, arguments):
        """Return (duration_ms, data_or_None, error_str_or_None)."""
        payload = {
            "jsonrpc": "2.0",
            "id": self._next_id,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
        }
        self._next_id += 1
        started = time.perf_counter()
        try:
            status, raw = self._post(payload)
        except Exception as exc:  # URLError, timeout, connection reset
            return (time.perf_counter() - started) * 1000.0, None, str(exc)
        duration_ms = (time.perf_counter() - started) * 1000.0
        if status != 200:
            return duration_ms, None, f"HTTP {status}: {raw[:300]}"
        try:
            resp = parse_sse_or_json(raw)
        except Exception as exc:
            return duration_ms, None, f"unparseable response: {exc}"
        if "error" in resp:
            err = resp["error"]
            return duration_ms, None, str(err.get("message", err))[:300]
        result = resp.get("result", {})
        if result.get("isError"):
            text = ""
            content = result.get("content") or []
            if content and isinstance(content[0], dict):
                text = str(content[0].get("text", ""))[:300]
            return duration_ms, None, text or "isError"
        if "structuredContent" in result:
            return duration_ms, result["structuredContent"], None
        content = result.get("content") or []
        if content and isinstance(content[0], dict) and "text" in content[0]:
            try:
                return duration_ms, json.loads(content[0]["text"]), None
            except json.JSONDecodeError:
                return duration_ms, None, "content text is not JSON"
        return duration_ms, None, "no structuredContent or text content"


def summarize(latencies):
    if not latencies:
        return {"count": 0, "median_ms": None, "p95_ms": None, "max_ms": None}
    ordered = sorted(latencies)
    rank = max(1, int(-(-len(ordered) * 95 // 100)))  # ceil(0.95 * n)
    return {
        "count": len(ordered),
        "median_ms": round(statistics.median(ordered), 3),
        "p95_ms": round(ordered[rank - 1], 3),
        "max_ms": round(max(ordered), 3),
    }


def discover(client):
    """Unmeasured discovery. Returns dict of discovered IDs."""
    _, data, err = client.call_tool(
        "youtube_search", {"q": "rust", "max_results": 5, "max_pages": 1}
    )
    if err or not isinstance(data, dict):
        raise SystemExit(f"discovery search failed: {err}")
    items = data.get("items") or []
    video_id = None
    channel_id = None
    for item in items:
        ident = item.get("id") or {}
        if not video_id and ident.get("videoId"):
            video_id = ident["videoId"]
        if not channel_id and ident.get("channelId"):
            channel_id = ident["channelId"]
    if not video_id:
        raise SystemExit("discovery search returned no videoId")
    if not channel_id:
        _, vdata, verr = client.call_tool(
            "youtube_videos_list", {"id": video_id}
        )
        if verr or not isinstance(vdata, dict):
            raise SystemExit(f"discovery videos_list failed: {verr}")
        vitems = vdata.get("items") or []
        if vitems:
            channel_id = (vitems[0].get("snippet") or {}).get("channelId")
    if not channel_id:
        raise SystemExit("discovery returned no channelId")
    _, pdata, perr = client.call_tool(
        "youtube_playlists_list", {"channel_id": channel_id}
    )
    if perr or not isinstance(pdata, dict):
        raise SystemExit(f"discovery playlists_list failed: {perr}")
    pitems = pdata.get("items") or []
    if not pitems or not pitems[0].get("id"):
        raise SystemExit("discovery playlists_list returned no playlist id")
    playlist_id = pitems[0]["id"]
    _, _, cerr = client.call_tool(
        "youtube_channel_recent",
        {
            "channel_id": channel_id,
            "max_results": 5,
            "include_video_details": True,
        },
    )
    if cerr:
        raise SystemExit(f"discovery channel_recent failed: {cerr}")

    # Transcript: try each distinct candidate from a second search.
    _, tdata, terr = client.call_tool(
        "youtube_search", {"q": "rust programming", "max_results": 5, "max_pages": 1}
    )
    if terr or not isinstance(tdata, dict):
        raise SystemExit(f"transcript discovery search failed: {terr}")
    candidates = []
    for item in tdata.get("items") or []:
        vid = (item.get("id") or {}).get("videoId")
        if vid and vid not in candidates:
            candidates.append(vid)
    if not candidates:
        raise SystemExit("transcript discovery search returned no videoIds")
    seen_errors = set()
    for vid in candidates:
        _, _, terr2 = client.call_tool("youtube_transcript", {"video_id": vid})
        if not terr2:
            return {
                "video_id": video_id,
                "channel_id": channel_id,
                "playlist_id": playlist_id,
                "transcript_video_id": vid,
            }
        seen_errors.add(terr2[:120])
    raise SystemExit(
        "no captioned video found among transcript discovery candidates "
        f"({len(candidates)} tried; errors: {sorted(seen_errors)})"
    )


def build_workloads(ids, cold, video_details):
    bypass = {"bypass_cache": True} if cold else {}
    return [
        ("youtube_quota_status", {}),
        ("youtube_search", {"q": "rust", "max_results": 5, "max_pages": 1, **bypass}),
        ("youtube_videos_list", {"id": ids["video_id"], **bypass}),
        ("youtube_channels_list", {"id": ids["channel_id"], **bypass}),
        ("youtube_playlists_list", {"channel_id": ids["channel_id"], **bypass}),
        (
            "youtube_playlist_items_list",
            {
                "playlist_id": ids["playlist_id"],
                "max_results": 5,
                "max_pages": 1,
                **bypass,
            },
        ),
        (
            "youtube_channel_recent",
            {
                "channel_id": ids["channel_id"],
                "max_results": 5,
                "include_video_details": video_details,
                **bypass,
            },
        ),
        (
            "youtube_transcript",
            {"video_id": ids["transcript_video_id"], **bypass},
        ),
    ]


DATA_TOOLS = {
    "youtube_search",
    "youtube_videos_list",
    "youtube_channels_list",
    "youtube_playlists_list",
    "youtube_playlist_items_list",
    "youtube_channel_recent",
    "youtube_transcript",
}


def check_cold_guard(client):
    _, data, err = client.call_tool("youtube_quota_status", {})
    if err or not isinstance(data, dict):
        raise SystemExit(f"cold guard quota_status failed: {err}")
    counters = data.get("counters") or {}
    checks = [
        ("search", counters.get("search", {}).get("remaining", 0), 30),
        ("non_search", counters.get("non_search", {}).get("remaining", 0), 500),
        ("transcript", counters.get("transcript", {}).get("remaining", 0), 50),
    ]
    for name, remaining, minimum in checks:
        if remaining < minimum:
            raise SystemExit(
                f"cold guard: {name}.remaining={remaining} < {minimum} "
                "required (fresh volume / new quota day needed)"
            )


def warmup_pass(client, workloads):
    for name, arguments in workloads:
        _, _, err = client.call_tool(name, arguments)
        if err:
            raise SystemExit(f"warmup {name} failed: {err}")


def run_serial(client, workloads, n, mode):
    client_stats = {}
    for name, arguments in workloads:
        latencies = []
        errors = 0
        for _ in range(n):
            duration_ms, data, err = client.call_tool(name, arguments)
            if err:
                errors += 1
                print(f"  {name}: error: {err}", file=sys.stderr)
                continue
            if mode == "warm" and name in DATA_TOOLS and not (
                isinstance(data, dict) and data.get("cached") is True
            ):
                raise SystemExit(
                    f"warm mode: {name} returned cached != true during "
                    "sampling (volume was not warm / container restarted)"
                )
            latencies.append(duration_ms)
        entry = summarize(latencies)
        entry["errors"] = errors
        client_stats[name] = entry
    return client_stats


def concurrent_worker(base_url, rounds, workloads, worker_index):
    client = Client(base_url)
    client.initialize()
    latencies = {name: [] for name, _ in workloads}
    uncached = 0
    for _ in range(rounds):
        for name, arguments in workloads:
            duration_ms, data, err = client.call_tool(name, arguments)
            if err:
                raise RuntimeError(f"concurrent {name} (worker {worker_index}): {err}")
            if name in DATA_TOOLS and not (
                isinstance(data, dict) and data.get("cached") is True
            ):
                uncached += 1
            latencies[name].append(duration_ms)
    return latencies, uncached


def run_concurrent(args, workloads):
    with ThreadPoolExecutor(max_workers=args.concurrency) as pool:
        futures = [
            pool.submit(concurrent_worker, args.base_url, args.n, workloads, i)
            for i in range(args.concurrency)
        ]
        merged = {name: [] for name, _ in workloads}
        uncached = 0
        for fut in futures:
            latencies, worker_uncached = fut.result()
            uncached += worker_uncached
            for name, values in latencies.items():
                merged[name].extend(values)
    if uncached:
        raise SystemExit(
            f"concurrent mode: {uncached} calls returned cached != true "
            "(warm volume required)"
        )
    return {name: {**summarize(values), "errors": 0} for name, values in merged.items()}


def fetch_diagnostics(client):
    _, data, err = client.call_tool("youtube_diagnostics", {})
    if err or not isinstance(data, dict):
        raise SystemExit(f"diagnostics failed: {err}")
    return data.get("perf") or []


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--base-url", default="http://127.0.0.1:8087")
    parser.add_argument("--mode", choices=["cold", "warm", "concurrent"], default="cold")
    parser.add_argument("--n", type=int, default=20)
    parser.add_argument("--concurrency", type=int, default=8)
    parser.add_argument("--out", default=None)
    parser.add_argument("--discover-only", action="store_true")
    parser.add_argument(
        "--channel-recent-video-details",
        action=argparse.BooleanOptionalAction,
        default=True,
    )
    args = parser.parse_args(argv)
    if args.n < 1 or args.concurrency < 1:
        parser.error("--n and --concurrency must be >= 1")
    started_at = datetime.now(timezone.utc).isoformat()
    out_path = Path(args.out) if args.out else Path(
        f"perf-results/{args.mode}-{int(time.time())}.json"
    )

    client = Client(args.base_url)
    client.initialize()
    ids = discover(client)

    if args.discover_only:
        payload = {
            "mode": args.mode,
            "n": args.n,
            "concurrency": args.concurrency,
            "git_sha": git_sha(),
            "started_at": started_at,
            "discovered": ids,
        }
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(payload, indent=2) + "\n")
        print(f"discovered: {json.dumps(ids, sort_keys=True)} -> {out_path}")
        return 0

    cold = args.mode == "cold"
    workloads = build_workloads(ids, cold, args.channel_recent_video_details)
    if cold:
        check_cold_guard(client)
    elif args.mode in ("warm", "concurrent"):
        warmup_pass(client, workloads)

    if args.mode == "concurrent":
        # Concurrent rounds use only warm, cache-only workloads (no search).
        concurrent_workloads = [
            ("youtube_quota_status", {}),
            ("youtube_videos_list", {"id": ids["video_id"]}),
            ("youtube_channels_list", {"id": ids["channel_id"]}),
            (
                "youtube_playlist_items_list",
                {
                    "playlist_id": ids["playlist_id"],
                    "max_results": 5,
                    "max_pages": 1,
                },
            ),
            (
                "youtube_channel_recent",
                {
                    "channel_id": ids["channel_id"],
                    "max_results": 5,
                    "include_video_details": True,
                },
            ),
        ]
        client_stats = run_concurrent(args, concurrent_workloads)
    else:
        client_stats = run_serial(client, workloads, args.n, args.mode)

    diagnostics_perf = fetch_diagnostics(client)

    payload = {
        "mode": args.mode,
        "n": args.n,
        "concurrency": args.concurrency,
        "git_sha": git_sha(),
        "started_at": started_at,
        "discovered": ids,
        "client": client_stats,
        "diagnostics_perf": diagnostics_perf,
    }
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(payload, indent=2) + "\n")
    print(f"wrote {out_path}")
    total_errors = sum(v.get("errors", 0) for v in client_stats.values())
    if total_errors:
        print(f"{total_errors} call(s) errored; see stderr", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
