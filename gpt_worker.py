#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
本地零 Antigravity 额度消耗的 GPT-6.2 自动编程执行器（直连本机 Magpie 127.0.0.1:3425）
用法:
  python E:\\wxliaotian\\gpt_worker.py "你的修改需求"
"""
import json
import os
import subprocess
import sys
import urllib.request
from pathlib import Path

WORKSPACE = Path(r"E:\wxliaotian")
MAGPIE_URL = "http://127.0.0.1:3425/v1/chat/completions"
DEFAULT_MODEL = os.environ.get("GPT_MODEL", "codex/gpt-6.2-sol")

TOOLS = [
    {
        "type": "function",
        "function": {
            "name": "read_file",
            "description": "读取工作区内文件的指定行范围（1-based）",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "相对 E:\\wxliaotian 或绝对路径"},
                    "start_line": {"type": "integer", "default": 1},
                    "end_line": {"type": "integer", "default": 260},
                },
                "required": ["path"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "edit_file",
            "description": "精确替换文件中的目标片段",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "target": {"type": "string"},
                    "replacement": {"type": "string"},
                },
                "required": ["path", "target", "replacement"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "run_cmd",
            "description": "在 E:\\wxliaotian 下执行 PowerShell 命令（如 rg / cargo check / cargo build --release）",
            "parameters": {
                "type": "object",
                "properties": {"command": {"type": "string"}},
                "required": ["command"],
            },
        },
    },
]


def resolve_path(p: str) -> Path:
     cand = Path(p)
     return cand if cand.is_absolute() else (WORKSPACE / cand)


def exec_tool(name: str, args: dict) -> str:
    try:
        if name == "read_file":
            fp = resolve_path(args["path"])
            lines = fp.read_text(encoding="utf-8", errors="replace").splitlines()
            s = max(1, int(args.get("start_line", 1)))
            e = min(len(lines), int(args.get("end_line", s + 250)))
            out = [f"{i}: {lines[i - 1]}" for i in range(s, e + 1)]
            return f"Total lines: {len(lines)}\n" + "\n".join(out)
        if name == "edit_file":
            fp = resolve_path(args["path"])
            txt = fp.read_text(encoding="utf-8")
            target = args["target"]
            if target not in txt:
                return "ERROR: target string not found in file"
            fp.write_text(txt.replace(target, args["replacement"], 1), encoding="utf-8")
            return f"OK: updated {fp}"
        if name == "run_cmd":
            proc = subprocess.run(
                ["powershell", "-NoProfile", "-Command", args["command"]],
                cwd=str(WORKSPACE),
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=180,
            )
            combined = (proc.stdout + "\n" + proc.stderr).strip()
            return f"exit={proc.returncode}\n{combined[-4000:]}"
    except Exception as exc:
        return f"ERROR: {exc}"
    return "ERROR: unknown tool"


def call_magpie(messages: list, model: str) -> dict:
    payload = json.dumps(
        {"model": model, "messages": messages, "tools": TOOLS, "temperature": 0.2},
        ensure_ascii=False,
    ).encode("utf-8")
    req = urllib.request.Request(
        MAGPIE_URL,
        data=payload,
        headers={"Content-Type": "application/json; charset=utf-8"},
        method="POST",
    )
    import time
    last_err = None
    for attempt in range(4):
        try:
            with urllib.request.urlopen(req, timeout=300) as resp:
                return json.loads(resp.read().decode("utf-8"))
        except Exception as e:  # 网络中断/休眠唤醒后连接被重置时自动重试
            last_err = e
            print(f"[magpie] 请求失败（第 {attempt + 1} 次）：{e}，10 秒后重试", flush=True)
            time.sleep(10)
    raise last_err


CONTEXT_FILE = Path(r"E:\wxliaotian\GPT_CONTEXT.md")
HANDOFF_FILE = Path(r"E:\wxliaotian\GPT_HANDOFF.md")


def _load_context() -> str:
    parts = []
    agents = Path(r"E:\wxliaotian\AGENTS.md")
    if agents.exists():
        parts.append(agents.read_text(encoding="utf-8"))
    if CONTEXT_FILE.exists():
        parts.append(CONTEXT_FILE.read_text(encoding="utf-8"))
    if HANDOFF_FILE.exists():
        tail = HANDOFF_FILE.read_text(encoding="utf-8")[-6000:]
        parts.append("=== 最近交接日志（末尾） ===\n" + tail)
    return "\n\n".join(parts)


def _append_handoff(task: str, result: str) -> None:
    import datetime
    ts = datetime.datetime.now().strftime("%Y-%m-%d %H:%M")
    with HANDOFF_FILE.open("a", encoding="utf-8") as f:
        f.write(f"\n## {ts}\n**任务**：{task[:800]}\n\n**结果**：\n{result}\n")


def run_task(task: str, max_steps: int = 18) -> str:
    messages = [
        {
            "role": "system",
            "content": (
                "你是 E:\\wxliaotian (纯 Rust 原生微信工作台 TraceMemo) 的首席工程师。"
                "工具链为 stable-x86_64-pc-windows-gnu（无 gcc/cl.exe，只用纯 Rust 依赖），"
                "PowerShell 5.1 不支持 &&，请用 ; if ($LASTEXITCODE -eq 0) { ... }。"
                "完成修改后务必执行 cargo check 或 cargo build --release -p tracememo-native 验证通过，最后用精简中文汇报结果。"
                "\n\n=== 项目协作上下文 ===\n" + _load_context()
            ),
        },
        {"role": "user", "content": task},
    ]
    for step in range(1, max_steps + 1):
        data = call_magpie(messages, DEFAULT_MODEL)
        msg = data["choices"][0]["message"]
        messages.append(msg)
        tool_calls = msg.get("tool_calls") or []
        if not tool_calls:
            return msg.get("content") or "(完成)"
        for tc in tool_calls:
            fn = tc["function"]["name"]
            raw_args = tc["function"].get("arguments") or "{}"
            args = json.loads(raw_args)
            print(f"[GPT-6.2 step {step}] -> {fn}({list(args.keys())})", flush=True)
            res = exec_tool(fn, args)
            messages.append({"role": "tool", "tool_call_id": tc["id"], "content": res})
    return "达到最大步数限制，请查看日志。"


if __name__ == "__main__":
    if len(sys.argv) < 2:
        print("用法: python E:\\wxliaotian\\gpt_worker.py \"你的修改需求\"")
        sys.exit(1)
    task_text = " ".join(sys.argv[1:])
    import os
    result = run_task(task_text, int(os.environ.get("GPT_MAX_STEPS", "18")))
    _append_handoff(task_text, result)
    print("\n=== GPT-6.2 执行结果 ===\n" + result)
