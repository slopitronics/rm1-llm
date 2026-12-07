#!/usr/bin/env bash
# Runs on the DGX Spark (192.168.1.5). Serves Nemotron 3.5 Super VL (120B total, ~12B active,
# NVFP4, image input) for rm1-llm. Bigger and slower than run-vllm-omni.sh, but knows more and
# reads pages better. Only one of the two fits at a time: this script stops the other first.
#
# Flags: the model card's DGX Spark (GB10) profile, 2026-12-06
#   https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Super-VL-120B-A12B-NVFP4 (Quick Start)
# with these changes for rm1-llm:
#   - served as "nemotron-super-vl" (set `model` in the tablet's config.toml to match);
#   - images: up to 8 per request (specs/conversation.md CV-13), no video;
#   - --max-model-len 65536: the card leaves it at the model's maximum; 64k is plenty here and
#     keeps the KV cache within the 0.75 memory share;
#   - tool-call flags kept so Open WebUI (port 8080) works ("auto" tool choice needs them).
# The cache mount must be host:container; a bare `-v /path` makes a throwaway volume and the
# model is downloaded again on every start.
# Not used: the vLLM recipes site's Spark profile (`--chat-template-content-format string`,
# text-only MTP): it would drop image content parts.
#
# First start downloads ~75 GB (model) plus the LiLiCorr draft model for speculative decoding.
set -euo pipefail
MODEL=nvidia/NVIDIA-Nemotron-3.5-Super-VL-120B-A12B-NVFP4
DRAFT_MODEL=nvidia/NVIDIA-Nemotron-3.5-Super-VL-120B-A12B-NVFP4-LiLiCorr
docker stop vllm 2>/dev/null || true   # the Omni server, if running (same container name)
docker run --rm --name vllm --gpus all --privileged \
    -v /mnt/model-cache/vllm/huggingface:/root/.cache/huggingface \
    --env "HF_TOKEN=${HF_TOKEN:-}" \
    -p 8000:8000 --ipc=host \
    vllm/vllm-openai:nightly-cf5cea2da37d3dfed27d2e0aa3041c3e553c2d57 \
    --model "$MODEL" \
    --served-model-name nemotron-super-vl \
    --trust-remote-code \
    --max-num-seqs 1 \
    --max-model-len 65536 \
    --gpu-memory-utilization 0.75 \
    --max-num-batched-tokens 8192 \
    --speculative_config.model "$DRAFT_MODEL" \
    --speculative_config.num_speculative_tokens 7 \
    --speculative_config.method dflash \
    --mamba-backend flashinfer \
    --mamba-ssm-cache-dtype float16 \
    --enable-mamba-cache-stochastic-rounding \
    --mamba-cache-philox-rounds 5 \
    --enable-mamba-shared-prefix-checkpoint \
    --block-size 64 \
    --prefix-match-unit 64 \
    --limit-mm-per-prompt '{"image": 8, "video": 0}' \
    --enable-auto-tool-choice --tool-call-parser qwen3_coder \
    --reasoning-parser nemotron_v3
