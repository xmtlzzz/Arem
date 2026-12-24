#!/usr/bin/env python3
"""Summarize one or more D01 StandardOnly JSON files as Markdown.

Usage:
    python scripts/summarize-d01.py D01.json [D01.json ...]

Reads inputs offline and read-only, writing Markdown to stdout. Only the
scene, product, build_label, and state fields are displayed as labels,
along with counts and timing summaries. Missing or invalid values are shown
as "-"; measured zeros are kept as zeros.
"""
from __future__ import annotations

import argparse
import json
import math
import re
import sys
from dataclasses import dataclass, field
from typing import Any, NoReturn

DEFAULT_SCENE = "File"
MISSING = "-"
REDACTED = "[redacted]"
SAFE_LABEL = re.compile(r"[A-Za-z0-9][A-Za-z0-9_. -]{0,63}\Z")
THIRD_PARTY = re.compile(r"bdz|kwps|qing|filesync|cloudmusic|hrshell|hrshred|yunshell|quark", re.I)
SAFE_DLL = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,127}\.dll\Z", re.I)
MEDIAN_FIELDS = (
    "click_to_shell_init_ms",
    "shell_selection_ms",
    "shell_setup_ms",
    "shell_wait_query_ms",
    "shell_query_to_probe_ms",
    "internal_total_ms",
)
CPU_FIELDS = ("owner_thread_cpu_ms", "explorer_cpu_ms")

GroupKey = tuple[str, str, str, str, str]


@dataclass
class Bucket:
    total: int = 0
    valid: int = 0
    pixel: list[float] = field(default_factory=list)
    medians: dict[str, list[float]] = field(
        default_factory=lambda: {name: [] for name in (*MEDIAN_FIELDS, *CPU_FIELDS)}
    )
    ratios: list[float] = field(default_factory=list)
    observed: int = 0
    modules: dict[str, list[Any]] = field(default_factory=dict)
    cold_samples: list[tuple[frozenset[str], frozenset[str], float | None]] = field(
        default_factory=list
    )


def fail(message: str) -> NoReturn:
    print(f"error: {message}", file=sys.stderr)
    raise SystemExit(2)


def clean_number(value: Any) -> float | None:
    """Return a finite non-negative float, or None for invalid/missing values."""
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    try:
        number = float(value)
    except (OverflowError, ValueError):
        return None
    if not math.isfinite(number) or number < 0:
        return None
    return 0.0 if number == 0 else number


def safe_label(value: Any, missing: str) -> str:
    if value is None:
        return missing
    if not isinstance(value, str):
        return REDACTED
    text = " ".join(value.split())
    if not text:
        return missing
    if not SAFE_LABEL.fullmatch(text):
        return REDACTED
    return text


def group_key(sample: Any) -> GroupKey:
    if not isinstance(sample, dict):
        return (DEFAULT_SCENE, MISSING, MISSING, MISSING, "")
    mode = sample.get("file_mode")
    mode = mode if mode in ("Fast", "Light", "CustomFirst") else ""
    return (
        safe_label(sample.get("scene"), DEFAULT_SCENE),
        safe_label(sample.get("product"), MISSING),
        safe_label(sample.get("build_label"), MISSING),
        safe_label(sample.get("state"), MISSING),
        mode,
    )


def module_set(value: Any) -> dict[str, str] | None:
    if not isinstance(value, list):
        return None
    names = [x.replace("\\", "/").rsplit("/", 1)[-1] for x in value if isinstance(x, str)]
    return {n.lower(): n for n in names if SAFE_DLL.fullmatch(n) and THIRD_PARTY.search(n)}


def is_cold(state: str) -> bool:
    return state.lower().startswith("cold")


def load_samples(source: str, index: int) -> list[Any]:
    try:
        if source == "-":
            payload = json.load(sys.stdin)
        else:
            with open(source, "r", encoding="utf-8-sig") as handle:
                payload = json.load(handle)
    except OSError:
        fail(f"input {index}: cannot read file")
    except UnicodeError:
        fail(f"input {index}: input is not valid UTF-8")
    except json.JSONDecodeError as exc:
        fail(f"input {index}: invalid JSON at line {exc.lineno}, column {exc.colno}")
    if not isinstance(payload, dict) or not isinstance(payload.get("samples"), list):
        fail(f"input {index}: expected a JSON object with a 'samples' array")
    if payload.get("complete") is False:
        fail(f"input {index}: interrupted benchmark, use a complete capture")
    return payload["samples"]


def add_sample(bucket: Bucket, sample: Any) -> None:
    bucket.total += 1
    if not isinstance(sample, dict) or sample.get("valid") is not True:
        return
    bucket.valid += 1

    pixel = clean_number(sample.get("pixel_change_ms"))
    if pixel is not None:
        bucket.pixel.append(pixel)

    for name in (*MEDIAN_FIELDS, *CPU_FIELDS):
        value = clean_number(sample.get(name))
        if value is not None:
            bucket.medians[name].append(value)

    query = clean_number(sample.get("shell_query_to_probe_ms"))
    if pixel is not None and query is not None and pixel > 0 and query <= pixel:
        bucket.ratios.append(query / pixel)
    before = module_set(sample.get("third_party_before"))
    after = module_set(sample.get("third_party_after"))
    if before is not None and after is not None:
        bucket.observed += 1
        for key in before.keys() | after.keys():
            stat = bucket.modules.setdefault(key, [after.get(key) or before[key], 0, []])
            if key in after and key not in before:
                stat[1] += 1
                stat[2].extend([] if pixel is None else [pixel])
        if is_cold(safe_label(sample.get("state"), MISSING)):
            bucket.cold_samples.append((frozenset(before), frozenset(after), query))


def median(values: list[float]) -> float | None:
    if not values:
        return None
    ordered = sorted(values)
    middle = len(ordered) // 2
    if len(ordered) % 2:
        return ordered[middle]
    low = ordered[middle - 1]
    high = ordered[middle]
    return low + (high - low) / 2.0


def nearest_rank_p95(values: list[float]) -> float | None:
    if not values:
        return None
    ordered = sorted(values)
    rank = (95 * len(ordered) + 99) // 100
    return ordered[rank - 1]


def fmt_ms(value: float | None) -> str:
    return MISSING if value is None else f"{value:.3f}"


def fmt_ratio(value: float | None) -> str:
    return MISSING if value is None else f"{value * 100:.2f}%"


def cold_module_cells(bucket: Bucket, module: str) -> list[str]:
    counts = {"preloaded": 0, "first": 0, "absent": 0}
    values: dict[str, list[float]] = {name: [] for name in counts}
    for before, after, query in bucket.cold_samples:
        name = "preloaded" if module in before else "first" if module in after else "absent"
        counts[name] += 1
        if query is not None:
            values[name].append(query)
    with_median = median(values["preloaded"] + values["first"])
    without_median = median(values["absent"])
    diff = (
        None
        if with_median is None or without_median is None
        else with_median - without_median
    )
    cells = [str(len(bucket.cold_samples))]
    for name in ("preloaded", "first", "absent"):
        cells.extend([
            str(counts[name]),
            fmt_ms(median(values[name])),
            str(len(values[name])),
        ])
    cells.extend([
        fmt_ms(with_median),
        str(len(values["preloaded"]) + len(values["first"])),
        fmt_ms(without_median),
        fmt_ms(diff),
    ])
    return cells


def render(buckets: dict[GroupKey, Bucket], input_count: int) -> None:
    total = sum(bucket.total for bucket in buckets.values())
    valid = sum(bucket.valid for bucket in buckets.values())
    headers = [
        "scene",
        "product",
        "build_label",
        "state",
        "valid/total",
        "pixel_change_ms P50",
        "pixel_change_ms P95 (nearest-rank)",
        "click_to_shell_init_ms median",
        "shell_selection_ms median",
        "shell_setup_ms median",
        "shell_wait_query_ms median",
        "shell_query_to_probe_ms median",
        "internal_total_ms median",
        "query_to_probe/pixel median (%)",
        "ratio coverage (pairs/valid)",
        *(
            header
            for name in CPU_FIELDS
            for header in (f"{name} median", f"{name} coverage (samples/valid)")
        ),
    ]
    align = ["---"] * 4 + ["---:"] * (len(headers) - 4)

    print("# D01 StandardOnly summary")
    print()
    print(f"- Inputs: {input_count}")
    print(f"- Samples: {valid} valid / {total} total")
    print(f"- Groups: {len(buckets)}")
    print()
    print(
        "Timings are in ms. `query_to_probe/pixel` is the per-sample "
        "`shell_query_to_probe_ms / pixel_change_ms` ratio. "
        "`-` means missing or invalid; measured zeros are kept."
    )
    print()
    print("| " + " | ".join(headers) + " |")
    print("| " + " | ".join(align) + " |")
    for key in sorted(buckets):
        bucket = buckets[key]
        medians = [fmt_ms(median(bucket.medians[name])) for name in MEDIAN_FIELDS]
        cells = [
            f"{key[0]} ({key[4]})" if key[4] else key[0],
            *key[1:4],
            f"{bucket.valid}/{bucket.total}",
            fmt_ms(median(bucket.pixel)),
            fmt_ms(nearest_rank_p95(bucket.pixel)),
            *medians,
            fmt_ratio(median(bucket.ratios)),
            f"{len(bucket.ratios)}/{bucket.valid}",
        ]
        for name in CPU_FIELDS:
            cells += [
                fmt_ms(median(bucket.medians[name])),
                f"{len(bucket.medians[name])}/{bucket.valid}",
            ]
        print("| " + " | ".join(cells) + " |")
    rows = []
    for key, bucket in buckets.items():
        scene = f"{key[0]} ({key[4]})" if key[4] else key[0]
        for module_key, stat in bucket.modules.items():
            rows.append((
                key[1], scene, key[2], key[3], stat[0],
                f"{stat[1]}/{bucket.observed}", stat[2],
                cold_module_cells(bucket, module_key),
            ))
    if not rows:
        return
    print()
    print("## Known third-party modules")
    print()
    print("Valid paired samples only. `newly loaded/observed` = newly-loaded / before+after "
          "observed samples. `pixel_change_ms` median (first display, newly loaded) is not a single DLL timing. "
          "Cold columns use valid cold-open pairs: preloaded = present before, first loaded = absent before "
          "and present after, absent = in neither. Query medians use valid `shell_query_to_probe_ms` values "
          "only; `valid` is the contributing count, and `-` means no data. `with module` combines preloaded "
          "and first loaded; `without module` is absent; `diff` is with median minus without median. "
          "Correlation only: these associations do not establish causation.")
    print()
    print("| product | scene+mode | build_label | state | module | newly loaded/observed | "
          "pixel_change_ms median (first display, newly loaded) | cold paired valid | "
          "preloaded n | preloaded shell_query_to_probe_ms median | preloaded shell_query_to_probe_ms valid | "
          "first loaded n | first loaded shell_query_to_probe_ms median | first loaded shell_query_to_probe_ms valid | "
          "absent n | absent shell_query_to_probe_ms median | absent shell_query_to_probe_ms valid | "
          "with module shell_query_to_probe_ms median | with module shell_query_to_probe_ms valid | "
          "without module shell_query_to_probe_ms median | "
          "with-without shell_query_to_probe_ms median diff (ms) |")
    print("| --- | --- | --- | --- | --- | ---: | ---: |" + " ---: |" * 14)
    for product, scene, build, state, name, count, first, cold_cells in sorted(
        rows, key=lambda row: (*row[:4], row[4].lower())
    ):
        print(f"| {product} | {scene} | {build} | {state} | {name} | {count} | "
              f"{fmt_ms(median(first))} | " + " | ".join(cold_cells) + " |")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="summarize-d01.py",
        description=(
            "Summarize one or more D01 StandardOnly JSON captures as Markdown "
            "(offline, read-only)."
        ),
        epilog="Example: python scripts/summarize-d01.py run1.json run2.json",
    )
    parser.add_argument(
        "inputs",
        nargs="+",
        metavar="JSON",
        help="D01 StandardOnly JSON file(s); use - to read from stdin",
    )
    args = parser.parse_args(argv)

    buckets: dict[GroupKey, Bucket] = {}
    for index, source in enumerate(args.inputs, start=1):
        samples = load_samples(source, index)
        for sample in samples:
            key = group_key(sample)
            add_sample(buckets.setdefault(key, Bucket()), sample)

    render(buckets, len(args.inputs))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
