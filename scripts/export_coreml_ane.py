#!/usr/bin/env python3
"""CoreML Apple Neural Engine (ANE) model exporter and graph rewrite verifier for VoxFlow."""

from __future__ import annotations

import argparse
import ast
import copy
import json
import math
import os
import random
import struct
import sys
import tempfile
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Callable, Sequence

ANE_ALIGNMENT_BYTES = 64
ANE_FP16_BYTES = 2
ANE_FP16_STRIDE_ELEMENTS = ANE_ALIGNMENT_BYTES // ANE_FP16_BYTES
ANE_MAX_SRAM_TILE_BYTES = 32 * 1024 * 1024
ANE_FP16_SAFE_CLAMP = 1.0e4
ANE_FP16_MASK_NEG = -1.0e4

POLISH_TOKEN_BUCKETS: tuple[int, ...] = (64, 128, 256)
STREAMING_ASR_CHUNK_MS_BUCKETS: tuple[int, ...] = (160, 320)
FINAL_ASR_WINDOW_SEC_BUCKETS: tuple[int, ...] = (5, 15)

# FluidAudio #828: Apple A16 ANE fails MLModel.load with CoreML plan error -14 on linear INT8 Conformer encoders.
A16_HARDWARE_IDENTIFIERS: frozenset[str] = frozenset(
    {"A16", "iPhone15,2", "iPhone15,3", "iPhone16,1", "iPhone16,2"}
)

APPLE_SILICON_FAMILIES: frozenset[str] = frozenset(
    {"M1", "M2", "M3", "M4", "M5", "A14", "A15", "A16", "A17", "A18", "A19"}
)


@dataclass(frozen=True)
class BC1STensorSpec:
    """4D (Batch=1, Channels=C, Height=1, Sequence=S_aligned) layout with 64-byte FP16 last-axis alignment."""

    channels: int
    logical_seq: int
    aligned_seq: int

    @classmethod
    def for_sequence(cls, channels: int, logical_seq: int) -> BC1STensorSpec:
        if channels <= 0 or logical_seq <= 0:
            raise ValueError(f"channels ({channels}) and logical_seq ({logical_seq}) must be positive")
        rem = logical_seq % ANE_FP16_STRIDE_ELEMENTS
        aligned = logical_seq if rem == 0 else logical_seq + (ANE_FP16_STRIDE_ELEMENTS - rem)
        return cls(channels=channels, logical_seq=logical_seq, aligned_seq=aligned)

    @property
    def shape(self) -> tuple[int, int, int, int]:
        return (1, self.channels, 1, self.aligned_seq)

    @property
    def row_stride_bytes(self) -> int:
        return self.aligned_seq * ANE_FP16_BYTES

    def is_64b_aligned(self) -> bool:
        return (self.row_stride_bytes % ANE_ALIGNMENT_BYTES) == 0


@dataclass(frozen=True)
class MLStateKVCacheSpec:
    """macOS 15+ / iOS 18+ CoreML ct.StateType zero-copy in-place KV cache contract."""

    num_layers: int
    num_kv_heads: int
    head_dim: int
    max_seq_len: int
    functions: tuple[str, ...] = ("prefill", "decode_single", "decode_pld_k9")

    @property
    def key_state_shape(self) -> tuple[int, int, int, int]:
        spec = BC1STensorSpec.for_sequence(self.num_kv_heads * self.head_dim, self.max_seq_len)
        return (self.num_layers, spec.channels, 1, spec.aligned_seq)

    @property
    def value_state_shape(self) -> tuple[int, int, int, int]:
        return self.key_state_shape

    @property
    def total_fp16_bytes(self) -> int:
        layers, ch, _, seq = self.key_state_shape
        return 2 * layers * ch * seq * ANE_FP16_BYTES


@dataclass(frozen=True)
class QuantizationPlan:
    """ANE weight compression plan guarding against A16 INT8 bug #828 and ungrouped LUT4 collapse."""

    target_chip: str
    compute_units: str
    asr_encoder_mode: str
    slm_decoder_mode: str
    slm_group_or_block_size: int
    embed_and_lm_head_mode: str
    argmax_in_model: bool = True
    argmax_num_chunks: int = 16


@dataclass(frozen=True)
class ANEExportManifest:
    """Serializable manifest emitted alongside exported .mlpackage bundles."""

    model_kind: str
    target_chip: str
    compute_units: str
    static_buckets: list[int]
    bc1s_alignment_bytes: int
    pow_square_rewritten: bool
    split_head_einsum: bool
    ffn_sram_tile_max_bytes: int
    mlstate_kv_cache: dict[str, Any] | None
    quantization: dict[str, Any]
    frozen_prompt_profiles: list[str] = field(
        default_factory=lambda: [
            "prose_document",
            "code_ide",
            "terminal_cli",
            "chat_messaging",
            "email",
            "selected_text_command",
        ]
    )


def select_static_bucket(length: int, buckets: Sequence[int]) -> int:
    """Selects the smallest static ANE bucket >= length, or raises ValueError if length exceeds max bucket."""
    if length <= 0:
        raise ValueError(f"sequence length must be positive, got {length}")
    for bucket in sorted(buckets):
        if length <= bucket:
            return bucket
    raise ValueError(f"length {length} exceeds maximum static ANE bucket {max(buckets)}")


def select_compute_units(target_chip: str) -> str:
    """Enforces Rule 1: .cpuAndNeuralEngine on Apple Silicon; .all fallback only on Intel x86_64."""
    normalized = target_chip.strip()
    if normalized.lower() in {"x86_64", "intel", "amd64"}:
        return "ALL"
    if normalized in A16_HARDWARE_IDENTIFIERS:
        return "CPU_AND_NE"
    for prefix in APPLE_SILICON_FAMILIES:
        if normalized.upper().startswith(prefix):
            return "CPU_AND_NE"
    if normalized.startswith("iPhone") or normalized.startswith("Mac"):
        return "CPU_AND_NE"
    raise ValueError(f"unrecognized target_chip '{target_chip}'")


def build_quantization_plan(
    target_chip: str,
    requested_asr_mode: str = "int8",
    requested_slm_mode: str = "lut6_grouped",
    slm_group_or_block_size: int = 16,
    allow_unsafe_a16_int8: bool = False,
) -> QuantizationPlan:
    """Builds a validated Rule 7 quantization plan with A16 #828 and ungrouped LUT4 guards."""
    compute_units = select_compute_units(target_chip)
    is_a16 = target_chip.strip() in A16_HARDWARE_IDENTIFIERS or target_chip.strip().upper().startswith("A16")

    if requested_slm_mode == "lut4_ungrouped":
        raise ValueError("global ungrouped LUT4 severely degrades SLM rewrite quality; use lut6_grouped or int4_block32")
    if requested_slm_mode == "lut6_grouped" and slm_group_or_block_size not in (8, 16, 32):
        raise ValueError(f"invalid LUT6 group_size {slm_group_or_block_size}; expected 8, 16, or 32")
    if requested_slm_mode == "int4_block" and slm_group_or_block_size != 32:
        raise ValueError(f"iOS 18+ / macOS 15+ blockwise INT4 requires block_size=32, got {slm_group_or_block_size}")
    if requested_slm_mode not in {"lut6_grouped", "int4_block", "fp16"}:
        raise ValueError(f"unsupported SLM quantization mode '{requested_slm_mode}'")

    asr_mode = requested_asr_mode
    if is_a16 and requested_asr_mode == "int8":
        if allow_unsafe_a16_int8:
            raise ValueError("FluidAudio #828: linear INT8 Conformer encoders fail MLModel.load (-14) on A16")
        asr_mode = "lut6_grouped_fp16_safe"

    return QuantizationPlan(
        target_chip=target_chip.strip(),
        compute_units=compute_units,
        asr_encoder_mode=asr_mode,
        slm_decoder_mode=requested_slm_mode,
        slm_group_or_block_size=slm_group_or_block_size,
        embed_and_lm_head_mode="lut8_or_fp16",
    )


class _PowSquareASTRewriter(ast.NodeTransformer):
    """FluidAudio #1242: M2 Pro ANE produces corrupted FP16 values on pow(x, 2); rewrite pure expressions to x * x."""

    def __init__(self) -> None:
        super().__init__()
        self.rewrites_applied = 0

    @staticmethod
    def _is_literal_two(node: ast.AST) -> bool:
        return (
            isinstance(node, ast.Constant)
            and isinstance(node.value, (int, float))
            and not isinstance(node.value, bool)
            and float(node.value) == 2.0
        )

    @staticmethod
    def _is_duplicable_pure_expr(node: ast.AST) -> bool:
        if isinstance(node, ast.Name):
            return True
        if isinstance(node, ast.Attribute):
            return _PowSquareASTRewriter._is_duplicable_pure_expr(node.value)
        if isinstance(node, ast.Subscript):
            return _PowSquareASTRewriter._is_duplicable_pure_expr(
                node.value
            ) and _PowSquareASTRewriter._is_duplicable_pure_expr(node.slice)
        if isinstance(node, ast.Constant):
            return True
        return False

    def _square_node(self, base: ast.expr, location_src: ast.AST) -> ast.expr:
        self.rewrites_applied += 1
        if self._is_duplicable_pure_expr(base):
            left = copy.deepcopy(base)
            right = copy.deepcopy(base)
            mul = ast.BinOp(left=left, op=ast.Mult(), right=right)
            return ast.copy_location(mul, location_src)
        param_name = "_ane_sq_v"
        lam = ast.Lambda(
            args=ast.arguments(
                posonlyargs=[],
                args=[ast.arg(arg=param_name)],
                kwonlyargs=[],
                kw_defaults=[],
                defaults=[],
            ),
            body=ast.BinOp(
                left=ast.Name(id=param_name, ctx=ast.Load()),
                op=ast.Mult(),
                right=ast.Name(id=param_name, ctx=ast.Load()),
            ),
        )
        call = ast.Call(func=lam, args=[base], keywords=[])
        return ast.copy_location(call, location_src)

    def visit_BinOp(self, node: ast.BinOp) -> ast.AST:
        node = self.generic_visit(node)  # type: ignore[assignment]
        if isinstance(node.op, ast.Pow) and self._is_literal_two(node.right):
            return self._square_node(node.left, node)
        return node

    def visit_Call(self, node: ast.Call) -> ast.AST:
        node = self.generic_visit(node)  # type: ignore[assignment]
        if node.keywords:
            return node
        if (
            isinstance(node.func, ast.Attribute)
            and node.func.attr == "pow"
            and len(node.args) == 1
            and self._is_literal_two(node.args[0])
        ):
            return self._square_node(node.func.value, node)
        if (
            isinstance(node.func, ast.Attribute)
            and node.func.attr == "pow"
            and isinstance(node.func.value, ast.Name)
            and node.func.value.id in {"torch", "math", "np", "numpy"}
            and len(node.args) == 2
            and self._is_literal_two(node.args[1])
        ):
            return self._square_node(node.args[0], node)
        if (
            isinstance(node.func, ast.Name)
            and node.func.id == "pow"
            and len(node.args) == 2
            and self._is_literal_two(node.args[1])
        ):
            return self._square_node(node.args[0], node)
        return node


def rewrite_pow_square_source(python_source: str) -> tuple[str, int]:
    """Rewrites all pow(x, 2), x.pow(2), torch.pow(x, 2), and x ** 2 occurrences into x * x."""
    tree = ast.parse(python_source)
    rewriter = _PowSquareASTRewriter()
    updated = rewriter.visit(tree)
    ast.fix_missing_locations(updated)
    return ast.unparse(updated), rewriter.rewrites_applied


def count_pow_square_ast_nodes(python_source: str) -> int:
    """Counts remaining pow(..., 2) or ** 2 AST nodes for verification."""
    tree = ast.parse(python_source)
    count = 0
    for node in ast.walk(tree):
        if isinstance(node, ast.BinOp) and isinstance(node.op, ast.Pow):
            if _PowSquareASTRewriter._is_literal_two(node.right):
                count += 1
        elif isinstance(node, ast.Call) and not node.keywords:
            if (
                isinstance(node.func, ast.Attribute)
                and node.func.attr == "pow"
                and len(node.args) == 1
                and _PowSquareASTRewriter._is_literal_two(node.args[0])
            ):
                count += 1
            elif (
                isinstance(node.func, ast.Attribute)
                and node.func.attr == "pow"
                and len(node.args) == 2
                and _PowSquareASTRewriter._is_literal_two(node.args[1])
            ):
                count += 1
            elif (
                isinstance(node.func, ast.Name)
                and node.func.id == "pow"
                and len(node.args) == 2
                and _PowSquareASTRewriter._is_literal_two(node.args[1])
            ):
                count += 1
    return count


def fp16_round(val: float) -> float:
    """Simulates IEEE-754 binary16 quantization and overflow behavior."""
    try:
        packed = struct.pack("<e", val)
    except OverflowError:
        return math.copysign(math.inf, val)
    return struct.unpack("<e", packed)[0]


def pack_bsc_to_bc1s(
    x_bsc: Sequence[Sequence[float]],
    channels: int,
    target_seq: int | None = None,
) -> tuple[list[list[float]], BC1STensorSpec]:
    """Packs rank-3 (1, S, C) activations into 64-byte-aligned 4D (1, C, 1, S_aligned) storage."""
    logical_seq = len(x_bsc)
    basis_seq = target_seq if target_seq is not None else logical_seq
    if basis_seq < logical_seq:
        raise ValueError(f"target_seq {basis_seq} < logical_seq {logical_seq}")
    spec = BC1STensorSpec.for_sequence(channels=channels, logical_seq=basis_seq)
    bc1s = [[0.0] * spec.aligned_seq for _ in range(channels)]
    for s_idx, token_vec in enumerate(x_bsc):
        if len(token_vec) != channels:
            raise ValueError(f"expected channel dim {channels}, got {len(token_vec)}")
        for c_idx, v in enumerate(token_vec):
            bc1s[c_idx][s_idx] = v
    return bc1s, spec


def unpack_bc1s_to_bsc(bc1s: Sequence[Sequence[float]], logical_seq: int) -> list[list[float]]:
    """Extracts the active logical_seq slice from (1, C, 1, S_aligned) back to (1, S, C)."""
    channels = len(bc1s)
    out = [[0.0] * channels for _ in range(logical_seq)]
    for c_idx in range(channels):
        row = bc1s[c_idx]
        for s_idx in range(logical_seq):
            out[s_idx][c_idx] = row[s_idx]
    return out


def linear_reference_bsc(
    x_bsc: Sequence[Sequence[float]],
    weight_out_in: Sequence[Sequence[float]],
    bias_out: Sequence[float] | None = None,
) -> list[list[float]]:
    """Reference rank-3 nn.Linear(D_in, D_out) over (1, S, D_in)."""
    d_out = len(weight_out_in)
    out: list[list[float]] = []
    for token in x_bsc:
        proj = [0.0] * d_out
        for o_idx in range(d_out):
            w_row = weight_out_in[o_idx]
            acc = bias_out[o_idx] if bias_out is not None else 0.0
            for i_idx, x_val in enumerate(token):
                acc += x_val * w_row[i_idx]
            proj[o_idx] = acc
        out.append(proj)
    return out


def conv2d_1x1_bc1s(
    x_bc1s: Sequence[Sequence[float]],
    weight_out_in: Sequence[Sequence[float]],
    bias_out: Sequence[float] | None = None,
) -> list[list[float]]:
    """Rule 2: 1x1 Conv2d over (1, C_in, 1, S_aligned) with weight (C_out, C_in, 1, 1)."""
    d_out = len(weight_out_in)
    d_in = len(x_bc1s)
    seq_aligned = len(x_bc1s[0])
    out = [[0.0] * seq_aligned for _ in range(d_out)]
    for o_idx in range(d_out):
        w_row = weight_out_in[o_idx]
        if len(w_row) != d_in:
            raise ValueError(f"weight in_channels {len(w_row)} != input channels {d_in}")
        b_val = bias_out[o_idx] if bias_out is not None else 0.0
        out_row = out[o_idx]
        if b_val != 0.0:
            for s_idx in range(seq_aligned):
                out_row[s_idx] = b_val
        for i_idx in range(d_in):
            w_val = w_row[i_idx]
            in_row = x_bc1s[i_idx]
            for s_idx in range(seq_aligned):
                out_row[s_idx] += w_val * in_row[s_idx]
    return out


def rmsnorm_ane_bc1s(
    x_bc1s: Sequence[Sequence[float]],
    gamma: Sequence[float],
    eps: float = 1.0e-6,
    simulate_fp16: bool = False,
) -> list[list[float]]:
    """Rule 6: Pre-clamped RMSNorm on BC1S using x * x (never pow(x, 2)) so FP16 never overflows."""
    channels = len(x_bc1s)
    seq_len = len(x_bc1s[0])
    out = [[0.0] * seq_len for _ in range(channels)]
    scale_limit = 128.0 if simulate_fp16 else 1.0

    for s_idx in range(seq_len):
        sq_sum = 0.0
        clamped_col = [0.0] * channels
        for c_idx in range(channels):
            v = max(-ANE_FP16_SAFE_CLAMP, min(ANE_FP16_SAFE_CLAMP, x_bc1s[c_idx][s_idx]))
            clamped_col[c_idx] = v
            v_scaled = v / scale_limit
            prod = v_scaled * v_scaled
            if simulate_fp16:
                prod = fp16_round(prod)
            sq_sum += prod
        mean_sq = (sq_sum / float(channels)) * (scale_limit * scale_limit)
        inv_rms = 1.0 / math.sqrt(mean_sq + eps)
        for c_idx in range(channels):
            val = clamped_col[c_idx] * inv_rms * gamma[c_idx]
            out[c_idx][s_idx] = fp16_round(val) if simulate_fp16 else val
    return out


def build_causal_and_padding_mask(query_seq: int, key_seq: int, valid_len: int, query_offset: int = 0) -> list[list[float]]:
    """Builds additive FP16-safe (-1e4) mask of shape (key_seq, query_seq) matching bkhq layout."""
    mask = [[0.0] * query_seq for _ in range(key_seq)]
    for k_idx in range(key_seq):
        for q_idx in range(query_seq):
            abs_q = query_offset + q_idx
            if abs_q < valid_len:
                if k_idx >= valid_len or k_idx > abs_q:
                    mask[k_idx][q_idx] = ANE_FP16_MASK_NEG
            else:
                if k_idx != abs_q:
                    mask[k_idx][q_idx] = ANE_FP16_MASK_NEG
    return mask


def sdpa_reference_bsc(
    q_bsc: Sequence[Sequence[float]],
    k_bsc: Sequence[Sequence[float]],
    v_bsc: Sequence[Sequence[float]],
    num_heads: int,
    causal: bool = True,
) -> list[list[float]]:
    """Reference multi-head Scaled Dot-Product Attention on unpadded (1, S, H * D_h)."""
    q_len = len(q_bsc)
    k_len = len(k_bsc)
    total_dim = len(q_bsc[0])
    head_dim = total_dim // num_heads
    scale = 1.0 / math.sqrt(float(head_dim))
    out = [[0.0] * total_dim for _ in range(q_len)]

    for h_idx in range(num_heads):
        c_start = h_idx * head_dim
        for q_idx in range(q_len):
            scores = [0.0] * k_len
            max_score = -math.inf
            for k_idx in range(k_len):
                if causal and k_idx > q_idx:
                    s_val = ANE_FP16_MASK_NEG
                else:
                    dot = 0.0
                    for d_idx in range(head_dim):
                        dot += q_bsc[q_idx][c_start + d_idx] * k_bsc[k_idx][c_start + d_idx]
                    s_val = dot * scale
                scores[k_idx] = s_val
                if s_val > max_score:
                    max_score = s_val
            exp_scores = [math.exp(s_val - max_score) for s_val in scores]
            denom = sum(exp_scores)
            for d_idx in range(head_dim):
                acc = 0.0
                for k_idx in range(k_len):
                    acc += (exp_scores[k_idx] / denom) * v_bsc[k_idx][c_start + d_idx]
                out[q_idx][c_start + d_idx] = acc
    return out


def split_head_einsum_ane_bc1s(
    q_bc1s: Sequence[Sequence[float]],
    k_bc1s: Sequence[Sequence[float]],
    v_bc1s: Sequence[Sequence[float]],
    num_heads: int,
    mask_kq: Sequence[Sequence[float]] | None = None,
) -> list[list[float]]:
    """Rule 3: apple/ml-ane-transformers per-head channel split + einsum('bchq,bkhc->bkhq') + einsum('bkhq,bchk->bchq')."""
    total_channels = len(q_bc1s)
    if total_channels % num_heads != 0:
        raise ValueError(f"channels {total_channels} not divisible by num_heads {num_heads}")
    head_dim = total_channels // num_heads
    q_seq = len(q_bc1s[0])
    k_seq = len(k_bc1s[0])
    scale = 1.0 / math.sqrt(float(head_dim))

    head_outputs: list[list[list[float]]] = []
    for h_idx in range(num_heads):
        c_offset = h_idx * head_dim
        qi = [q_bc1s[c_offset + d_idx] for d_idx in range(head_dim)]
        ki_t = [[k_bc1s[c_offset + d_idx][k_idx] for d_idx in range(head_dim)] for k_idx in range(k_seq)]
        vi = [v_bc1s[c_offset + d_idx] for d_idx in range(head_dim)]

        scores_kq = [[0.0] * q_seq for _ in range(k_seq)]
        for k_idx in range(k_seq):
            ki_vec = ki_t[k_idx]
            mask_row = mask_kq[k_idx] if mask_kq is not None else None
            for q_idx in range(q_seq):
                dot = 0.0
                for d_idx in range(head_dim):
                    dot += (qi[d_idx][q_idx] * scale) * ki_vec[d_idx]
                if mask_row is not None:
                    dot += mask_row[q_idx]
                scores_kq[k_idx][q_idx] = dot

        weights_kq = [[0.0] * q_seq for _ in range(k_seq)]
        for q_idx in range(q_seq):
            max_s = max(scores_kq[k_idx][q_idx] for k_idx in range(k_seq))
            exps = [math.exp(scores_kq[k_idx][q_idx] - max_s) for k_idx in range(k_seq)]
            denom = sum(exps)
            inv_denom = 1.0 / denom
            for k_idx in range(k_seq):
                weights_kq[k_idx][q_idx] = exps[k_idx] * inv_denom

        ctx_cq = [[0.0] * q_seq for _ in range(head_dim)]
        for d_idx in range(head_dim):
            vi_row = vi[d_idx]
            ctx_row = ctx_cq[d_idx]
            for q_idx in range(q_seq):
                acc = 0.0
                for k_idx in range(k_seq):
                    acc += weights_kq[k_idx][q_idx] * vi_row[k_idx]
                ctx_row[q_idx] = acc
        head_outputs.append(ctx_cq)

    merged: list[list[float]] = []
    for ctx_cq in head_outputs:
        merged.extend(ctx_cq)
    return merged


def compute_ffn_sram_chunk_count(
    hidden_dim: int,
    intermediate_dim: int,
    seq_bucket: int,
    sram_budget_bytes: int = ANE_MAX_SRAM_TILE_BYTES,
) -> int:
    """Computes FFN intermediate channel split count so weights + activations fit ANE 32 MB L2 SRAM."""
    chunks = 1
    while True:
        tile_inter = math.ceil(intermediate_dim / chunks)
        up_gate_down_weights = 3 * hidden_dim * tile_inter * ANE_FP16_BYTES
        activations = (2 * hidden_dim + 3 * tile_inter) * seq_bucket * ANE_FP16_BYTES
        if (up_gate_down_weights + activations) <= sram_budget_bytes:
            return chunks
        chunks += 1


def split_ffn_swiglu_bc1s(
    x_bc1s: Sequence[Sequence[float]],
    w_gate: Sequence[Sequence[float]],
    w_up: Sequence[Sequence[float]],
    w_down: Sequence[Sequence[float]],
    num_chunks: int,
) -> list[list[float]]:
    """Executes SRAM-tiled SwiGLU FFN on BC1S using chunked 1x1 Conv2d projections."""
    hidden_dim = len(x_bc1s)
    inter_dim = len(w_gate)
    seq_len = len(x_bc1s[0])
    chunk_size = math.ceil(inter_dim / num_chunks)
    accum = [[0.0] * seq_len for _ in range(hidden_dim)]

    for chunk_idx in range(num_chunks):
        start = chunk_idx * chunk_size
        end = min(start + chunk_size, inter_dim)
        if start >= end:
            break
        gate_tile = conv2d_1x1_bc1s(x_bc1s, w_gate[start:end])
        up_tile = conv2d_1x1_bc1s(x_bc1s, w_up[start:end])
        act_tile = [[0.0] * seq_len for _ in range(end - start)]
        for c_idx in range(end - start):
            g_row = gate_tile[c_idx]
            u_row = up_tile[c_idx]
            a_row = act_tile[c_idx]
            for s_idx in range(seq_len):
                g_val = g_row[s_idx]
                silu = g_val / (1.0 + math.exp(-max(-40.0, min(40.0, g_val))))
                a_row[s_idx] = silu * u_row[s_idx]
        w_down_tile = [row[start:end] for row in w_down]
        down_tile = conv2d_1x1_bc1s(act_tile, w_down_tile)
        for h_idx in range(hidden_dim):
            for s_idx in range(seq_len):
                accum[h_idx][s_idx] += down_tile[h_idx][s_idx]
    return accum


def in_model_chunked_argmax(
    logits: Sequence[float],
    num_chunks: int = 16,
) -> tuple[list[tuple[int, float]], int, float]:
    """Rule 5: Fuses per-chunk argmax inside CoreML LM head, returning [(local_idx, max_val)] + host winner."""
    vocab_size = len(logits)
    if vocab_size == 0 or num_chunks <= 0:
        raise ValueError("vocab_size and num_chunks must be positive")
    chunk_span = math.ceil(vocab_size / num_chunks)
    chunk_pairs: list[tuple[int, float]] = []

    for chunk_idx in range(num_chunks):
        start = chunk_idx * chunk_span
        end = min(start + chunk_span, vocab_size)
        if start >= end:
            chunk_pairs.append((0, -math.inf))
            continue
        best_local = 0
        best_val = logits[start]
        for local_i in range(1, end - start):
            val = logits[start + local_i]
            if val > best_val:
                best_val = val
                best_local = local_i
        chunk_pairs.append((best_local, best_val))

    global_best_idx = 0
    global_best_val = -math.inf
    for chunk_idx, (local_idx, max_val) in enumerate(chunk_pairs):
        abs_idx = chunk_idx * chunk_span + local_idx
        if abs_idx < vocab_size and max_val > global_best_val:
            global_best_val = max_val
            global_best_idx = abs_idx
    return chunk_pairs, global_best_idx, global_best_val


class FrozenKVCacheState:
    """Simulates macOS 15+ MLState in-place KV buffer with O(1) system-prompt snapshot clone."""

    def __init__(self, channels: int, max_seq: int) -> None:
        self.spec = BC1STensorSpec.for_sequence(channels=channels, logical_seq=max_seq)
        self.keys = [[0.0] * self.spec.aligned_seq for _ in range(channels)]
        self.values = [[0.0] * self.spec.aligned_seq for _ in range(channels)]
        self.cursor = 0

    def clone_snapshot(self) -> FrozenKVCacheState:
        copy_state = FrozenKVCacheState(self.spec.channels, self.spec.logical_seq)
        for c_idx in range(self.spec.channels):
            copy_state.keys[c_idx][: self.cursor] = self.keys[c_idx][: self.cursor]
            copy_state.values[c_idx][: self.cursor] = self.values[c_idx][: self.cursor]
        copy_state.cursor = self.cursor
        return copy_state

    def write_slice(self, start_pos: int, k_slice: Sequence[Sequence[float]], v_slice: Sequence[Sequence[float]]) -> None:
        span = len(k_slice[0])
        if start_pos + span > self.spec.aligned_seq:
            raise ValueError("KV cache capacity exceeded")
        for c_idx in range(self.spec.channels):
            for offset in range(span):
                self.keys[c_idx][start_pos + offset] = k_slice[c_idx][offset]
                self.values[c_idx][start_pos + offset] = v_slice[c_idx][offset]
        self.cursor = start_pos + span


class PromptLookupSpeculativeDecoder:
    """Input-Transcript Prompt Lookup Speculative Decoding (PLD, K=8) verifier."""

    def __init__(self, draft_k: int = 8, ngram_orders: tuple[int, ...] = (3, 2, 1)) -> None:
        self.draft_k = draft_k
        self.ngram_orders = ngram_orders

    def build_index(self, source_tokens: Sequence[int]) -> dict[tuple[int, ...], int]:
        """Builds an O(N) earliest-continuation n-gram hash table over the input transcript."""
        table: dict[tuple[int, ...], int] = {}
        total = len(source_tokens)
        for n_order in self.ngram_orders:
            if total <= n_order:
                continue
            for idx in range(total - n_order):
                key = tuple(source_tokens[idx : idx + n_order])
                if key not in table:
                    table[key] = idx + n_order
        return table

    def propose_draft(
        self,
        generated_prefix: Sequence[int],
        source_tokens: Sequence[int],
        index: dict[tuple[int, ...], int],
    ) -> list[int]:
        """Proposes up to K=8 draft continuation tokens from the input transcript."""
        for n_order in self.ngram_orders:
            if len(generated_prefix) < n_order:
                continue
            key = tuple(generated_prefix[-n_order:])
            if key in index:
                start = index[key]
                end = min(start + self.draft_k, len(source_tokens))
                return list(source_tokens[start:end])
        return []

    def decode_with_verification(
        self,
        prompt_tokens: Sequence[int],
        source_tokens: Sequence[int],
        batch_target_oracle: Callable[[Sequence[int], int], list[int]],
        eos_token: int,
        max_new_tokens: int,
    ) -> tuple[list[int], int]:
        """Executes PLD K=8 batch-(K+1) parallel verification, guaranteeing exact greedy equivalence."""
        index = self.build_index(source_tokens)
        context = list(prompt_tokens)
        emitted: list[int] = []
        forward_passes = 0

        first_pred = batch_target_oracle(context, 1)[0]
        forward_passes += 1
        context.append(first_pred)
        emitted.append(first_pred)
        if first_pred == eos_token:
            return emitted, forward_passes

        while len(emitted) < max_new_tokens:
            draft = self.propose_draft(context, source_tokens, index)
            if not draft:
                nxt = batch_target_oracle(context, 1)[0]
                forward_passes += 1
                context.append(nxt)
                emitted.append(nxt)
                if nxt == eos_token:
                    break
                continue

            candidate_seq = context + draft
            target_preds = batch_target_oracle(candidate_seq, len(draft) + 1)
            forward_passes += 1

            accepted_all = True
            for d_idx, draft_tok in enumerate(draft):
                verified_tok = target_preds[d_idx + 0]
                if draft_tok == verified_tok:
                    context.append(draft_tok)
                    emitted.append(draft_tok)
                    if draft_tok == eos_token or len(emitted) >= max_new_tokens:
                        return emitted, forward_passes
                else:
                    context.append(verified_tok)
                    emitted.append(verified_tok)
                    accepted_all = False
                    if verified_tok == eos_token or len(emitted) >= max_new_tokens:
                        return emitted, forward_passes
                    break

            if accepted_all and len(emitted) < max_new_tokens:
                bonus_tok = target_preds[len(draft)]
                context.append(bonus_tok)
                emitted.append(bonus_tok)
                if bonus_tok == eos_token:
                    break

        return emitted, forward_passes


def write_manifest_atomically(manifest: ANEExportManifest, output_path: Path) -> None:
    """Writes export manifest atomically via temp file + os.replace."""
    output_path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(dir=str(output_path.parent), prefix=".tmp_ane_manifest_", suffix=".json")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            json.dump(asdict(manifest), handle, indent=2, sort_keys=True)
            handle.write("\n")
        os.replace(tmp_name, output_path)
    except Exception:
        if os.path.exists(tmp_name):
            os.unlink(tmp_name)
        raise


def build_export_manifest(model_kind: str, target_chip: str) -> ANEExportManifest:
    """Constructs the canonical CoreML ANE export manifest for a VoxFlow model component."""
    if model_kind == "polish_slm":
        buckets = list(POLISH_TOKEN_BUCKETS)
        kv_spec = MLStateKVCacheSpec(num_layers=24, num_kv_heads=2, head_dim=64, max_seq_len=256)
        kv_dict: dict[str, Any] | None = {
            "key_state_shape": list(kv_spec.key_state_shape),
            "value_state_shape": list(kv_spec.value_state_shape),
            "total_fp16_bytes": kv_spec.total_fp16_bytes,
            "functions": list(kv_spec.functions),
        }
    elif model_kind == "edit_tagger":
        buckets = list(POLISH_TOKEN_BUCKETS)
        kv_dict = None
    elif model_kind == "streaming_asr":
        buckets = list(STREAMING_ASR_CHUNK_MS_BUCKETS)
        kv_dict = None
    elif model_kind == "final_asr":
        buckets = list(FINAL_ASR_WINDOW_SEC_BUCKETS)
        kv_dict = None
    elif model_kind == "silero_vad":
        buckets = [32, 256]
        kv_dict = None
    else:
        raise ValueError(f"unknown model_kind '{model_kind}'")

    q_plan = build_quantization_plan(target_chip=target_chip)
    return ANEExportManifest(
        model_kind=model_kind,
        target_chip=q_plan.target_chip,
        compute_units=q_plan.compute_units,
        static_buckets=buckets,
        bc1s_alignment_bytes=ANE_ALIGNMENT_BYTES,
        pow_square_rewritten=True,
        split_head_einsum=True,
        ffn_sram_tile_max_bytes=ANE_MAX_SRAM_TILE_BYTES,
        mlstate_kv_cache=kv_dict,
        quantization=asdict(q_plan),
    )


def _max_abs_diff_2d(a: Sequence[Sequence[float]], b: Sequence[Sequence[float]]) -> float:
    if len(a) != len(b) or (a and len(a[0]) != len(b[0])):
        raise AssertionError(f"shape mismatch: ({len(a)}, {len(a[0]) if a else 0}) vs ({len(b)}, {len(b[0]) if b else 0})")
    worst = 0.0
    for r_idx in range(len(a)):
        row_a = a[r_idx]
        row_b = b[r_idx]
        for c_idx in range(len(row_a)):
            diff = abs(row_a[c_idx] - row_b[c_idx])
            if diff > worst:
                worst = diff
    return worst


def run_self_test() -> int:
    """Executes all 7 CoreML ANE graph rewrite, hardware erratum, and numerical parity checks."""
    rng = random.Random(20261226)
    results: list[tuple[str, str]] = []

    seq_len, d_in, d_out = 37, 48, 64
    x_bsc = [[rng.uniform(-1.5, 1.5) for _ in range(d_in)] for _ in range(seq_len)]
    w_lin = [[rng.uniform(-0.4, 0.4) for _ in range(d_in)] for _ in range(d_out)]
    b_lin = [rng.uniform(-0.2, 0.2) for _ in range(d_out)]

    ref_lin = linear_reference_bsc(x_bsc, w_lin, b_lin)
    x_bc1s, spec = pack_bsc_to_bc1s(x_bsc, channels=d_in)
    assert spec.shape == (1, d_in, 1, 64), f"unexpected BC1S shape {spec.shape}"
    assert spec.is_64b_aligned(), "BC1S row stride must be 64-byte aligned"
    conv_bc1s = conv2d_1x1_bc1s(x_bc1s, w_lin, b_lin)
    conv_unpacked = unpack_bc1s_to_bsc(conv_bc1s, logical_seq=seq_len)
    err_conv = _max_abs_diff_2d(ref_lin, conv_unpacked)
    assert err_conv < 1.0e-12, f"1x1 Conv2d vs Linear mismatch: {err_conv}"
    results.append(
        ("1. BC1S 1x1 Conv2d == Linear & 64B alignment", f"PASS (shape={spec.shape}, stride={spec.row_stride_bytes}B, max_err={err_conv:.2e})")
    )

    num_heads, head_dim = 4, 16
    model_dim = num_heads * head_dim
    attn_seq = 29
    q_bsc = [[rng.uniform(-0.8, 0.8) for _ in range(model_dim)] for _ in range(attn_seq)]
    k_bsc = [[rng.uniform(-0.8, 0.8) for _ in range(model_dim)] for _ in range(attn_seq)]
    v_bsc = [[rng.uniform(-0.8, 0.8) for _ in range(model_dim)] for _ in range(attn_seq)]

    ref_sdpa = sdpa_reference_bsc(q_bsc, k_bsc, v_bsc, num_heads=num_heads, causal=True)
    q_bc1s, q_spec = pack_bsc_to_bc1s(q_bsc, channels=model_dim)
    k_bc1s, _ = pack_bsc_to_bc1s(k_bsc, channels=model_dim)
    v_bc1s, _ = pack_bsc_to_bc1s(v_bsc, channels=model_dim)
    mask_kq = build_causal_and_padding_mask(q_spec.aligned_seq, q_spec.aligned_seq, valid_len=attn_seq)
    ane_sdpa_bc1s = split_head_einsum_ane_bc1s(q_bc1s, k_bc1s, v_bc1s, num_heads=num_heads, mask_kq=mask_kq)
    ane_sdpa = unpack_bc1s_to_bsc(ane_sdpa_bc1s, logical_seq=attn_seq)
    err_sdpa = _max_abs_diff_2d(ref_sdpa, ane_sdpa)
    assert err_sdpa < 1.0e-6, f"split einsum vs SDPA mismatch: {err_sdpa}"

    sram_chunks = compute_ffn_sram_chunk_count(hidden_dim=2048, intermediate_dim=8192, seq_bucket=256)
    assert sram_chunks >= 4, f"expected wide FFN to split into >= 4 SRAM chunks, got {sram_chunks}"
    inter_small = 96
    w_gate = [[rng.uniform(-0.3, 0.3) for _ in range(model_dim)] for _ in range(inter_small)]
    w_up = [[rng.uniform(-0.3, 0.3) for _ in range(model_dim)] for _ in range(inter_small)]
    w_down = [[rng.uniform(-0.3, 0.3) for _ in range(inter_small)] for _ in range(model_dim)]
    ffn_mono = split_ffn_swiglu_bc1s(q_bc1s, w_gate, w_up, w_down, num_chunks=1)
    ffn_tiled = split_ffn_swiglu_bc1s(q_bc1s, w_gate, w_up, w_down, num_chunks=4)
    err_ffn = _max_abs_diff_2d(ffn_mono, ffn_tiled)
    assert err_ffn < 1.0e-12, f"tiled FFN mismatch: {err_ffn}"
    results.append(
        ("2. Split-Head einsum == SDPA & FFN SRAM tiling", f"PASS (sdpa_err={err_sdpa:.2e}, ffn_err={err_ffn:.2e}, 2048x8192_chunks={sram_chunks})")
    )

    class _ScalarTensor:
        def __init__(self, val: float) -> None:
            self.val = float(val)

        def pow(self, exp: float) -> _ScalarTensor:
            return _ScalarTensor(self.val ** exp)

        def __pow__(self, exp: float) -> _ScalarTensor:
            return _ScalarTensor(self.val ** exp)

        def __mul__(self, other: Any) -> _ScalarTensor:
            rhs = other.val if isinstance(other, _ScalarTensor) else float(other)
            return _ScalarTensor(self.val * rhs)

        def __add__(self, other: Any) -> _ScalarTensor:
            rhs = other.val if isinstance(other, _ScalarTensor) else float(other)
            return _ScalarTensor(self.val + rhs)

    class _MockTorch:
        @staticmethod
        def pow(tensor: _ScalarTensor, exp: float) -> _ScalarTensor:
            return tensor.pow(exp)

    sample_norm_src = """
def sample_rms_norm(vec, eps):
    a = vec ** 2
    b = vec.pow(2)
    c = pow(vec + 1.0, 2)
    d = torch.pow(vec, 2.0)
    return (a + b + c + d) + eps
"""
    assert count_pow_square_ast_nodes(sample_norm_src) == 4
    rewritten_src, rewrite_count = rewrite_pow_square_source(sample_norm_src)
    assert rewrite_count == 4, f"expected 4 rewrites, got {rewrite_count}"
    assert count_pow_square_ast_nodes(rewritten_src) == 0, f"pow(..., 2) survived rewrite:\n{rewritten_src}"
    ns_orig: dict[str, Any] = {"torch": _MockTorch}
    ns_new: dict[str, Any] = {"torch": _MockTorch}
    exec(sample_norm_src, ns_orig)
    exec(rewritten_src, ns_new)
    for test_val in (-7.25, 0.0, 3.125, 42.5):
        t_in = _ScalarTensor(test_val)
        v_orig = ns_orig["sample_rms_norm"](t_in, 1e-6).val
        v_new = ns_new["sample_rms_norm"](t_in, 1e-6).val
        assert abs(v_orig - v_new) < 1.0e-12

    # IEEE-754 binary16 max normal value is 65504; 300.0 * 300.0 = 90000 overflows without pre-norm scaling.
    assert math.isinf(fp16_round(300.0 * 300.0))
    high_dyn_bc1s = [[300.0 if c % 2 == 0 else -450.0] for c in range(16)]
    normed_fp16 = rmsnorm_ane_bc1s(high_dyn_bc1s, gamma=[1.0] * 16, simulate_fp16=True)
    assert all(math.isfinite(row[0]) for row in normed_fp16), "RMSNormANE FP16 overflowed"
    results.append(
        ("3. M2 Pro #1242 pow(x,2)->x*x AST & FP16 guard", f"PASS (rewrites={rewrite_count}, remaining_pow2=0, fp16_300_finite=True)")
    )

    assert select_static_bucket(19, POLISH_TOKEN_BUCKETS) == 64
    assert select_static_bucket(65, POLISH_TOKEN_BUCKETS) == 128
    assert select_static_bucket(200, POLISH_TOKEN_BUCKETS) == 256
    assert select_static_bucket(160, STREAMING_ASR_CHUNK_MS_BUCKETS) == 160
    assert select_static_bucket(240, STREAMING_ASR_CHUNK_MS_BUCKETS) == 320
    assert select_static_bucket(4, FINAL_ASR_WINDOW_SEC_BUCKETS) == 5
    assert select_static_bucket(12, FINAL_ASR_WINDOW_SEC_BUCKETS) == 15

    gamma = [rng.uniform(0.8, 1.2) for _ in range(model_dim)]
    q_b64, spec64 = pack_bsc_to_bc1s(q_bsc, channels=model_dim, target_seq=64)
    k_b64, _ = pack_bsc_to_bc1s(k_bsc, channels=model_dim, target_seq=64)
    v_b64, _ = pack_bsc_to_bc1s(v_bsc, channels=model_dim, target_seq=64)
    mask64 = build_causal_and_padding_mask(spec64.aligned_seq, spec64.aligned_seq, valid_len=attn_seq)
    out64 = rmsnorm_ane_bc1s(split_head_einsum_ane_bc1s(q_b64, k_b64, v_b64, num_heads, mask64), gamma)

    q_b128, spec128 = pack_bsc_to_bc1s(q_bsc, channels=model_dim, target_seq=128)
    k_b128, _ = pack_bsc_to_bc1s(k_bsc, channels=model_dim, target_seq=128)
    v_b128, _ = pack_bsc_to_bc1s(v_bsc, channels=model_dim, target_seq=128)
    mask128 = build_causal_and_padding_mask(spec128.aligned_seq, spec128.aligned_seq, valid_len=attn_seq)
    out128 = rmsnorm_ane_bc1s(split_head_einsum_ane_bc1s(q_b128, k_b128, v_b128, num_heads, mask128), gamma)

    slice64 = unpack_bc1s_to_bsc(out64, logical_seq=attn_seq)
    slice128 = unpack_bc1s_to_bsc(out128, logical_seq=attn_seq)
    bucket_err = _max_abs_diff_2d(slice64, slice128)
    assert bucket_err < 1.0e-6, f"static bucket 64 vs 128 padding leak: {bucket_err}"
    results.append(
        ("4. Static bucket padding & causal mask parity", f"PASS (bucket64_vs_128_err={bucket_err:.2e})")
    )

    base_kv = FrozenKVCacheState(channels=32, max_seq=128)
    sys_k = [[float(c + s) for s in range(16)] for c in range(32)]
    sys_v = [[float(c - s) for s in range(16)] for c in range(32)]
    base_kv.write_slice(0, sys_k, sys_v)
    cloned_kv = base_kv.clone_snapshot()
    cloned_kv.write_slice(16, [[99.0] * 4 for _ in range(32)], [[-99.0] * 4 for _ in range(32)])
    assert base_kv.cursor == 16 and cloned_kv.cursor == 20
    assert base_kv.keys[0][16] == 0.0 and cloned_kv.keys[0][16] == 99.0

    raw_transcript_tokens = [
        10, 11, 12, 900, 13, 14, 15, 16, 17, 18, 19, 20,
        901, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31,
        32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43,
    ]
    clean_target_tokens = [t for t in raw_transcript_tokens if t < 900] + [999]
    prompt_prefix = [1, 2, 3]

    def target_oracle(seq: Sequence[int], tail_count: int) -> list[int]:
        preds: list[int] = []
        total_len = len(seq)
        for pos in range(total_len - tail_count, total_len):
            gen_idx = pos - (len(prompt_prefix) - 1)
            if 0 <= gen_idx < len(clean_target_tokens):
                preds.append(clean_target_tokens[gen_idx])
            else:
                preds.append(999)
        return preds

    greedy_out: list[int] = []
    greedy_ctx = list(prompt_prefix)
    greedy_passes = 0
    while len(greedy_out) < 40:
        tok = target_oracle(greedy_ctx, 1)[0]
        greedy_passes += 1
        greedy_ctx.append(tok)
        greedy_out.append(tok)
        if tok == 999:
            break

    pld = PromptLookupSpeculativeDecoder(draft_k=8)
    pld_out, pld_passes = pld.decode_with_verification(
        prompt_tokens=prompt_prefix,
        source_tokens=raw_transcript_tokens,
        batch_target_oracle=target_oracle,
        eos_token=999,
        max_new_tokens=40,
    )
    assert pld_out == greedy_out, f"PLD K=8 diverged from greedy: {pld_out} != {greedy_out}"
    assert pld_passes <= 7, f"expected <= 7 verification passes for 35 tokens, got {pld_passes}"
    results.append(
        ("5. MLState KV clone + PLD K=8 draft verification", f"PASS (tokens={len(pld_out)}, greedy_passes={greedy_passes} -> pld_passes={pld_passes})")
    )

    vocab_size = 151_936
    logits = [rng.uniform(-8.0, 8.0) for _ in range(vocab_size)]
    logits[117_403] = 19.75
    logits[142_001] = 19.75
    chunk_pairs, ane_idx, ane_val = in_model_chunked_argmax(logits, num_chunks=16)
    ref_val = max(logits)
    ref_idx = logits.index(ref_val)
    assert ane_idx == ref_idx == 117_403 and abs(ane_val - ref_val) < 1.0e-12
    full_bytes = vocab_size * ANE_FP16_BYTES
    chunk_bytes = len(chunk_pairs) * 2 * ANE_FP16_BYTES
    reduction_pct = 100.0 * (1.0 - (chunk_bytes / full_bytes))
    results.append(
        ("6. Fused in-model chunked argmax (V=151,936)", f"PASS (winner={ane_idx}, dma={full_bytes}B->{chunk_bytes}B, -{reduction_pct:.2f}%)")
    )

    m4_plan = build_quantization_plan("M4", requested_asr_mode="int8", requested_slm_mode="lut6_grouped")
    assert m4_plan.compute_units == "CPU_AND_NE" and m4_plan.asr_encoder_mode == "int8"

    intel_plan = build_quantization_plan("x86_64")
    assert intel_plan.compute_units == "ALL"

    for a16_id in ("A16", "iPhone15,2", "iPhone15,3", "iPhone16,1", "iPhone16,2"):
        a16_plan = build_quantization_plan(a16_id, requested_asr_mode="int8")
        assert a16_plan.compute_units == "CPU_AND_NE"
        assert a16_plan.asr_encoder_mode == "lut6_grouped_fp16_safe"

    caught_a16_force = False
    try:
        build_quantization_plan("iPhone15,2", requested_asr_mode="int8", allow_unsafe_a16_int8=True)
    except ValueError:
        caught_a16_force = True
    assert caught_a16_force, "must reject forced linear INT8 on A16 (#828)"

    caught_lut4 = False
    try:
        build_quantization_plan("M3", requested_slm_mode="lut4_ungrouped")
    except ValueError:
        caught_lut4 = True
    assert caught_lut4, "must reject global ungrouped LUT4 on SLM"

    with tempfile.TemporaryDirectory() as tmp_dir:
        manifest_path = Path(tmp_dir) / "polish_slm_M4.manifest.json"
        manifest = build_export_manifest("polish_slm", "M4")
        write_manifest_atomically(manifest, manifest_path)
        loaded = json.loads(manifest_path.read_text(encoding="utf-8"))
        assert loaded["compute_units"] == "CPU_AND_NE"
        assert loaded["static_buckets"] == [64, 128, 256]

    results.append(
        ("7. Quantization & A16 #828 FP16/LUT6 guard", "PASS (M4=CPU_AND_NE/int8, A16=lut6_grouped_fp16_safe, x86_64=ALL, lut4_ungrouped=rejected)")
    )

    print("VoxFlow CoreML ANE Exporter & Graph Verifier (--self-test)")
    for label, detail in results:
        print(f"  [{detail.split()[0]}] {label}: {detail[5:]}")
    print(f"All {len(results)}/7 CoreML ANE checks passed.")
    return 0


def _export_coreml_bundle(model_kind: str, target_chip: str, output_dir: Path) -> int:
    """Writes validated ANE manifest and invokes coremltools converter when available on macOS hosts."""
    manifest = build_export_manifest(model_kind=model_kind, target_chip=target_chip)
    manifest_path = output_dir / f"{model_kind}_{manifest.target_chip}.ane_manifest.json"
    write_manifest_atomically(manifest, manifest_path)
    print(f"Wrote ANE export manifest: {manifest_path}")

    try:
        import coremltools as ct  # type: ignore[import-not-found]
        import torch  # type: ignore[import-not-found]
    except ImportError:
        print("coremltools/torch not installed in this environment; manifest verified and written.")
        return 0

    class _BC1SConvBlock(torch.nn.Module):
        def __init__(self, channels: int = 64) -> None:
            super().__init__()
            self.proj = torch.nn.Conv2d(channels, channels, kernel_size=1)

        def forward(self, x: Any) -> Any:
            clamped = torch.clamp(x, -ANE_FP16_SAFE_CLAMP, ANE_FP16_SAFE_CLAMP)
            rms = torch.sqrt(torch.mean(clamped * clamped, dim=1, keepdim=True) + 1.0e-6)
            return self.proj(clamped / rms)

    bucket = manifest.static_buckets[0]
    spec = BC1STensorSpec.for_sequence(channels=64, logical_seq=bucket)
    module = _BC1SConvBlock(64).eval()
    sample = torch.zeros(spec.shape, dtype=torch.float32)
    traced = torch.jit.trace(module, sample)
    cu_map = {
        "CPU_AND_NE": ct.ComputeUnit.CPU_AND_NE,
        "ALL": ct.ComputeUnit.ALL,
    }
    mlmodel = ct.convert(
        traced,
        inputs=[ct.TensorType(name="hidden_bc1s", shape=spec.shape, dtype=float)],
        compute_precision=ct.precision.FLOAT16,
        compute_units=cu_map[manifest.compute_units],
        minimum_deployment_target=ct.target.macOS15,
    )
    pkg_path = output_dir / f"{model_kind}_{manifest.target_chip}_b{bucket}.mlpackage"
    mlmodel.save(str(pkg_path))
    print(f"Saved CoreML ANE package: {pkg_path}")
    return 0


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="VoxFlow CoreML ANE Exporter & Graph Verifier")
    parser.add_argument("--self-test", action="store_true", help="Run all 7 ANE graph & numerical parity checks")
    parser.add_argument(
        "--model-kind",
        choices=("silero_vad", "streaming_asr", "final_asr", "edit_tagger", "polish_slm"),
        default="polish_slm",
    )
    parser.add_argument("--target-chip", default="M4", help="Target Apple Silicon or x86_64 identifier")
    parser.add_argument("--output-dir", type=Path, default=None, help="Directory for exported manifest / .mlpackage")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    if args.output_dir is not None:
        return _export_coreml_bundle(args.model_kind, args.target_chip, args.output_dir)

    parser.print_help()
    return 0


if __name__ == "__main__":
    sys.exit(main())
