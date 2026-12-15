#!/usr/bin/env python3
"""Prune src/config/ai/presets_catalog.json to the 30 mainstream built-in
providers and embed compact pricing ("p") from opencode-v2's models-dev
v2 snapshot.
"""

from __future__ import annotations

import json
import math
import sys
from pathlib import Path
from typing import Any

BUILTIN_PROVIDER_IDS: list[str] = [
    # International first-party (5)
    "openai",
    "anthropic",
    "google",
    "xai",
    "mistral",
    # Aggregators & platforms (8)
    "openrouter",
    "github-copilot",
    "opencode",
    "opencode-go",
    "azure",
    "groq",
    "fireworks-ai",
    "togetherai",
    # Domestic first-party & coding plans (16)
    "deepseek",
    "alibaba",
    "alibaba-cn",
    "alibaba-coding-plan",
    "alibaba-coding-plan-cn",
    "zhipuai",
    "zhipuai-coding-plan",
    "zai",
    "moonshotai",
    "moonshotai-cn",
    "kimi-code-plan-cn",
    "minimax",
    "minimax-cn",
    "volcengine",
    "volcengine-coding-plan",
    "siliconflow-cn",
    # Local inference (1)
    "lmstudio",
]

BUILTIN_PROVIDER_SET = set(BUILTIN_PROVIDER_IDS)

DEFAULT_SNAPSHOT_PATH = Path(
    "/Users/yonah/projects/agent/opencode-v2/packages/core/src/models-dev/snapshot.txt"
)


def valid_number(value: Any) -> float | None:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    f = float(value)
    if not math.isfinite(f) or f < 0.0:
        return None
    return f


def clean_num(value: float) -> int | float:
    if value == 0.0:
        return 0
    if value.is_integer():
        return int(value)
    return value


def extract_cache_write(cache: Any) -> float | None:
    if not isinstance(cache, dict):
        return None

    def parse_ttl_seconds(key: str) -> int | None:
        raw = key.strip().lower()
        if len(raw) < 2:
            return None
        unit = raw[-1]
        mult = {"s": 1, "m": 60, "h": 3600, "d": 86400}.get(unit)
        if mult is None:
            return None
        try:
            n = int(raw[:-1])
        except ValueError:
            return None
        return n * mult if n >= 0 else None

    def first_val(node: Any) -> float | None:
        n = valid_number(node)
        if n is not None:
            return n
        if isinstance(node, dict):
            if "price" in node:
                p = valid_number(node["price"])
                if p is not None:
                    return p
            best_ttl: tuple[int, float] | None = None
            fallback: float | None = None
            for k, v in node.items():
                p = valid_number(v)
                if p is None and isinstance(v, dict):
                    p = valid_number(v.get("price"))
                if p is None:
                    continue
                secs = parse_ttl_seconds(k)
                if secs is not None:
                    if best_ttl is None or secs < best_ttl[0]:
                        best_ttl = (secs, p)
                elif fallback is None:
                    fallback = p
            if best_ttl is not None:
                return best_ttl[1]
            if fallback is not None:
                return fallback
        if isinstance(node, list):
            for item in node:
                p = first_val(item)
                if p is not None:
                    return p
        return None

    direct = first_val(cache.get("write"))
    if direct is not None:
        return direct
    explicit = cache.get("explicit")
    if isinstance(explicit, dict):
        return first_val(explicit.get("write"))
    return None


def extract_cache_read(cache: Any) -> float | None:
    if not isinstance(cache, dict):
        return None
    read = cache.get("read")
    n = valid_number(read)
    if n is not None:
        return n
    if isinstance(read, dict):
        return valid_number(read.get("price"))
    return None


def parse_context_gt(when: Any) -> int | None:
    if not isinstance(when, dict) or len(when) != 1 or "context" not in when:
        return None
    ctx = when["context"]
    if not isinstance(ctx, dict):
        return None
    if "gt" in ctx:
        v = valid_number(ctx["gt"])
        if v is not None:
            return int(v)
    if "gte" in ctx:
        v = valid_number(ctx["gte"])
        if v is not None:
            return max(0, int(v) - 1)
    return None


def parse_v2_cost(cost: Any) -> dict[str, Any] | None:
    if not isinstance(cost, dict):
        return None
    text = cost.get("text")
    if not isinstance(text, dict):
        return None
    inp = text.get("input")
    out = text.get("output")
    if not isinstance(inp, dict) or not isinstance(out, dict):
        return None

    def is_per_token(unit: Any) -> bool:
        return unit is None or unit == "token"

    if not is_per_token(inp.get("unit")) or not is_per_token(out.get("unit")):
        return {"i": 0, "o": 0, "r": 0, "w": 0}

    base_in = valid_number(inp.get("price"))
    base_out = valid_number(out.get("price"))
    if base_in is None and base_out is None:
        return None

    cache = inp.get("cache")
    base_read = extract_cache_read(cache)
    base_write = extract_cache_write(cache)

    tiers_map: dict[int, dict[str, float]] = {}

    for ov in inp.get("overrides") or []:
        if not isinstance(ov, dict):
            continue
        gt = parse_context_gt(ov.get("when"))
        if gt is None:
            continue
        entry = tiers_map.setdefault(gt, {})
        p = valid_number(ov.get("price"))
        if p is not None:
            entry["i"] = p
        ov_cache = ov.get("cache")
        r = extract_cache_read(ov_cache)
        if r is not None:
            entry["r"] = r
        w = extract_cache_write(ov_cache)
        if w is not None:
            entry["w"] = w

    for ov in out.get("overrides") or []:
        if not isinstance(ov, dict):
            continue
        gt = parse_context_gt(ov.get("when"))
        if gt is None:
            continue
        entry = tiers_map.setdefault(gt, {})
        p = valid_number(ov.get("price"))
        if p is not None:
            entry["o"] = p

    result: dict[str, Any] = {}
    if base_in is not None:
        result["i"] = clean_num(base_in)
    if base_out is not None:
        result["o"] = clean_num(base_out)
    if base_read is not None:
        result["r"] = clean_num(base_read)
    if base_write is not None:
        result["w"] = clean_num(base_write)

    if tiers_map:
        tiers: list[dict[str, Any]] = []
        for gt in sorted(tiers_map.keys()):
            fields = tiers_map[gt]
            if not fields:
                continue
            tier_obj: dict[str, Any] = {"g": gt}
            for k in ("i", "o", "r", "w"):
                if k in fields:
                    tier_obj[k] = clean_num(fields[k])
            tiers.append(tier_obj)
        if tiers:
            result["t"] = tiers

    return result if result else None


def normalize_modalities(raw: Any) -> list[list[str]] | None:
    if not isinstance(raw, dict):
        return None
    inp = raw.get("input")
    out = raw.get("output")
    if not isinstance(inp, list) and not isinstance(out, list):
        return None

    def norm_list(items: Any) -> list[str]:
        if not isinstance(items, list):
            return []
        res: list[str] = []
        for item in items:
            if not isinstance(item, str):
                continue
            val = "image" if item.startswith("image/") else item
            if val not in res:
                res.append(val)
        return res

    return [norm_list(inp), norm_list(out)]


def variant_params_for_effort(
    provider_id: str,
    provider_transport: str,
    model_id: str,
    model_transport: str | None,
    effort: str,
) -> dict[str, Any]:
    is_google = provider_id == "google" or provider_transport == "google"
    is_legacy_gemini = model_id.startswith("gemini-1") or model_id.startswith("gemini-2")
    is_responses = model_transport == "openai-responses" or provider_id == "openai"
    is_anthropic = provider_id == "anthropic" or provider_transport == "anthropic"
    is_alibaba = provider_id.startswith("alibaba")
    is_deepseek = provider_id == "deepseek" or "deepseek" in model_id.lower()

    if is_google and not is_legacy_gemini:
        return {"includeThoughts": True, "thinkingLevel": effort}
    if is_google:
        budget_map = {
            "minimal": 512,
            "low": 2048,
            "medium": 8192,
            "high": 16000,
            "xhigh": 24576,
            "max": 24576,
        }
        return {
            "includeThoughts": True,
            "thinkingBudget": budget_map.get(effort, 16000),
        }
    if is_responses:
        return {
            "reasoningEffort": effort,
            "reasoningSummary": "auto",
            "include": ["reasoning.encrypted_content"],
        }
    if is_anthropic:
        return {"effort": effort}
    if is_alibaba:
        return {"reasoningEffort": effort, "enableThinking": True}
    if is_deepseek:
        return {
            "reasoningEffort": effort,
            "requestExtra": {"thinking": {"type": "enabled"}},
        }
    return {"reasoningEffort": effort}


def toggle_off_variant_params(
    provider_id: str,
    provider_transport: str,
    model_id: str,
    model_transport: str | None,
) -> dict[str, Any] | None:
    is_google = provider_id == "google" or provider_transport == "google"
    is_responses = model_transport == "openai-responses" or provider_id == "openai"
    is_anthropic = provider_id == "anthropic" or provider_transport == "anthropic"
    is_alibaba = provider_id.startswith("alibaba")
    is_deepseek = provider_id == "deepseek" or "deepseek" in model_id.lower()

    if is_google:
        return {"includeThoughts": False, "thinkingBudget": 0}
    if is_deepseek:
        return {"requestExtra": {"thinking": {"type": "disabled"}}}
    if is_alibaba:
        return {"enableThinking": False}
    if is_responses or is_anthropic:
        return None
    return {"reasoningEffort": "none"}


def build_reasoning_variants(
    provider_id: str,
    provider_transport: str,
    model_id: str,
    model_transport: str | None,
    snap_model: dict[str, Any],
) -> tuple[dict[str, Any], str | None]:
    caps = snap_model.get("capabilities")
    reasoning = caps.get("reasoning") if isinstance(caps, dict) else None
    if reasoning is None:
        reasoning = snap_model.get("reasoning")
    if isinstance(reasoning, bool):
        if not reasoning:
            return {}, None
        toggle = False
        efforts: list[str] = []
        default_val: str | None = None
    elif isinstance(reasoning, dict):
        if reasoning.get("supported") is False:
            return {}, None
        toggle = bool(reasoning.get("toggle", False))
        efforts = []
        for item in reasoning.get("effort") or []:
            if not isinstance(item, str):
                continue
            v = item.strip()
            if not v or v == "default" or v in efforts:
                continue
            efforts.append(v)
        default_node = reasoning.get("default")
        raw_default = (
            default_node.get("value") if isinstance(default_node, dict) else None
        )
        default_val = (
            raw_default.strip()
            if isinstance(raw_default, str)
            and raw_default.strip()
            and raw_default.strip() != "default"
            else None
        )
    else:
        return {}, None

    is_deepseek = provider_id == "deepseek" or "deepseek" in model_id.lower()
    variants: dict[str, Any] = {}
    if toggle or (not efforts and is_deepseek):
        none_params = toggle_off_variant_params(
            provider_id, provider_transport, model_id, model_transport
        )
        if none_params is not None:
            variants["none"] = none_params
    levels = efforts if efforts else (["low", "high", "max"] if is_deepseek else ["low", "medium", "high"])
    for level in levels:
        if level == "none":
            none_params = toggle_off_variant_params(
                provider_id, provider_transport, model_id, model_transport
            )
            if none_params is not None:
                variants["none"] = none_params
            continue
        variants[level] = variant_params_for_effort(
            provider_id, provider_transport, model_id, model_transport, level
        )
    if default_val and default_val in variants:
        chosen_default: str | None = default_val
    elif "high" in variants:
        chosen_default = "high"
    elif variants:
        chosen_default = next(iter(variants))
    else:
        chosen_default = None
    return variants, chosen_default


def main() -> int:
    repo_root = Path(__file__).resolve().parent.parent
    catalog_path = repo_root / "src/config/ai/presets_catalog.json"
    snapshot_path = (
        Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_SNAPSHOT_PATH
    )

    if not snapshot_path.is_file():
        print(f"error: snapshot not found: {snapshot_path}", file=sys.stderr)
        return 1

    with catalog_path.open("r", encoding="utf-8") as f:
        catalog = json.load(f)
    with snapshot_path.open("r", encoding="utf-8") as f:
        snapshot = json.load(f)

    kept_providers: list[dict[str, Any]] = []
    seen_ids: set[str] = set()
    total_models = 0
    priced_models = 0
    tiered_models = 0

    for provider in catalog.get("providers", []):
        pid = provider.get("id")
        if pid not in BUILTIN_PROVIDER_SET:
            continue
        seen_ids.add(pid)
        provider_transport = provider.get("transport", "openai-compatible")
        snap_models = (snapshot.get(pid) or {}).get("models") or {}

        existing_by_id: dict[str, dict[str, Any]] = {
            m["i"]: m for m in provider.get("models", []) if isinstance(m, dict) and "i" in m
        }
        merged_by_id: dict[str, dict[str, Any]] = {}

        # 1. Start with existing models (preserving non-snapshot local models like lmstudio).
        for mid, model in existing_by_id.items():
            m_copy = {k: v for k, v in model.items() if k != "p"}
            if pid == "lmstudio":
                m_copy["p"] = {"i": 0, "o": 0, "r": 0, "w": 0}
            merged_by_id[mid] = m_copy

        # 2. Overlay snapshot models as authoritative for capabilities/variants/limits/pricing.
        for model_key, snap_model in snap_models.items():
            if not isinstance(snap_model, dict):
                continue
            if snap_model.get("status") == "deprecated":
                continue
            if snap_model.get("type") not in (None, "chat"):
                continue
            mid = (snap_model.get("id") or model_key).strip()
            if not mid:
                continue
            limit = snap_model.get("limit")
            if not isinstance(limit, dict):
                continue
            ctx = valid_number(limit.get("context"))
            out_lim = valid_number(limit.get("output"))
            if not ctx or not out_lim:
                continue

            existing = existing_by_id.get(mid, {})
            name = (snap_model.get("name") or mid).strip() or mid
            api = snap_model.get("api")
            model_transport: str | None = (
                "openai-responses"
                if isinstance(api, dict) and "responses" in api
                else existing.get("t")
            )
            if pid == "openai" and model_transport is None:
                model_transport = "openai-responses"

            entry: dict[str, Any] = {
                "i": mid,
                "n": name,
                "l": [int(ctx), int(out_lim)],
            }
            if model_transport:
                entry["t"] = model_transport
            modalities = normalize_modalities(snap_model.get("modalities")) or existing.get("m")
            if modalities:
                entry["m"] = modalities
            variants, default_variant = build_reasoning_variants(
                pid, provider_transport, mid, model_transport, snap_model
            )
            if variants:
                entry["v"] = variants
                if default_variant:
                    entry["d"] = default_variant
            pricing = parse_v2_cost(snap_model.get("cost")) or existing.get("p")
            if pricing is not None:
                entry["p"] = pricing
            merged_by_id[mid] = entry

        new_models = [merged_by_id[k] for k in sorted(merged_by_id.keys())]
        for m in new_models:
            total_models += 1
            if "p" in m:
                priced_models += 1
                if isinstance(m["p"], dict) and "t" in m["p"]:
                    tiered_models += 1

        p_copy = dict(provider)
        p_copy["models"] = new_models
        kept_providers.append(p_copy)

    missing = [pid for pid in BUILTIN_PROVIDER_IDS if pid not in seen_ids]
    if missing:
        print(f"error: missing providers in catalog: {missing}", file=sys.stderr)
        return 1

    # Keep A-Z name sort order (same as original catalog)
    kept_providers.sort(key=lambda p: (p.get("name", "").lower(), p.get("id", "")))

    out_data = {"providers": kept_providers}
    with catalog_path.open("w", encoding="utf-8") as f:
        json.dump(out_data, f, ensure_ascii=False, indent=2)
        f.write("\n")

    print(
        f"Synced {len(kept_providers)} providers, {total_models} models "
        f"({priced_models} priced, {tiered_models} with context tiers)."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
