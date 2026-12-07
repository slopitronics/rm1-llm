#!/usr/bin/env bash
# Runs on the DGX Spark (192.168.1.5). Serves Nemotron 3 Nano Omni (image input) for rm1-llm.
# Flags put together from the HF model card, vLLM recipe and NVIDIA's Spark playbook.
# Images per request: 8 (was 1), so a conversation can carry handwritten follow-up questions
# (specs/conversation.md CV-13). Each request holds at most one page image (~3k tokens at
# 1404x1872); the rest are small handwriting crops, so 8 fits in the 32k context.
set -euo pipefail
docker run --rm --name vllm --gpus all \
    -v /mnt/model-cache/vllm/huggingface:/root/.cache/huggingface \
    --env "HF_TOKEN=${HF_TOKEN:-}" \
    -p 8000:8000 --ipc=host \
    vllm/vllm-openai:v0.20.0 \
    --model nvidia/Nemotron-3-Nano-Omni-30B-A3B-Reasoning-NVFP4 \
    --served-model-name nemotron-omni \
    --trust-remote-code \
    --max-model-len 32768 \
    --max-num-seqs 8 \
    --gpu-memory-utilization 0.8 \
    --kv-cache-dtype fp8 \
    --limit-mm-per-prompt '{"image": 8, "video": 0, "audio": 0}' \
    --reasoning-parser nemotron_v3   # TODO confirm on model card
