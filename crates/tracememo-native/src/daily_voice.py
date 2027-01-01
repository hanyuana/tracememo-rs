"""Local F5 voice selected for TraceMemo blackboard daily reports."""
import json
import os
import re
import sys
from pathlib import Path

import cn2an
import numpy as np
import soundfile as sf
import torch
import torchaudio
from scipy import signal
from scipy.ndimage import median_filter
from safetensors.torch import load_file

base = Path("E:/小米互传/voice-work")
voice = Path("F:/ai-content-lab/runtime/models/heixiaohu-v5")
os.environ["HF_HUB_OFFLINE"] = "1"
os.environ["PATH"] = str(base / "bin") + os.pathsep + os.environ["PATH"]
torch.set_num_threads(4)

def read_audio(path, **kwargs):
    samples, rate = sf.read(path, dtype="float32", always_2d=True)
    return torch.from_numpy(samples.T.copy()), rate

torchaudio.load = read_audio
from f5_tts.api import F5TTS

def finish(samples, rate):
    x = np.asarray(samples, dtype=np.float64)
    hop = rate // 100
    rms = np.sqrt(np.mean(x[:len(x)//hop*hop].reshape(-1, hop)**2, axis=1))
    silent = median_filter(rms, size=3) < 10**(-42/20)
    edges = np.flatnonzero(np.diff(np.r_[False, silent, False])).reshape(-1, 2)*hop
    for start, end in reversed(edges):
        if end-start <= rate*.25:
            continue
        keep = .09 if start == 0 or end >= len(x)-hop else .19
        cut = end-start-round(keep*rate)
        left = (start+end-cut)//2
        right = left+cut
        n = round(.005*rate)
        w = np.linspace(0, 1, n)
        x = np.r_[x[:left-n], x[left-n:left]*(1-w)+x[right-n:right]*w, x[right:]]
    low = signal.sosfiltfilt(signal.butter(2, 5300, fs=rate, output="sos"), x)
    soft = .84*x + .16*low
    b,a = signal.iirpeak(7000, 3.3, fs=rate)
    soft -= (1-10**(-1.5/20))*signal.filtfilt(b,a,soft)
    rng = np.random.default_rng(920)
    ir = np.zeros(round(.12*rate))
    for t,g in [(0.013,.017),(.021,-.013),(.032,.010),(.047,.006)]:
        ir[round(t*rate)] = g
    tail = rng.normal(size=len(ir))*np.exp(-np.arange(len(ir))/(rate*.021))
    tail[:round(.023*rate)] = 0
    ir += .009*tail/np.linalg.norm(tail)
    noise = signal.sosfilt(signal.butter(2,[90,4800],fs=rate,btype="bandpass",output="sos"),rng.normal(size=len(x)))
    y = soft + signal.fftconvolve(soft,ir)[:len(x)] + noise*(10**(-66/20))/np.sqrt(np.mean(noise**2))
    return y*min(np.linalg.norm(x)/np.linalg.norm(y), .97/max(np.abs(y)))

def spoken_text(text):
    """Spoken form only. The renderer keeps the original script for captions."""
    digits = "零一二三四五六七八九"
    def serial(value):
        return "".join(digits[int(c)] for c in value)
    def money(m):
        whole, tenth = m.groups()
        if int(whole) == 0:
            return cn2an.an2cn(whole+"."+tenth) + "万"
        return cn2an.an2cn(whole) + "万" + (digits[int(tenth)] if tenth != "0" else "")
    text = re.sub(r"揽境(?=[^，。！？、；：,.!?;:\s])", "揽境，", text)
    text = re.sub(r"(马自达)([0-9]+)\s+(?=[0-9]+\.[0-9])",
                  lambda m: m[1]+serial(m[2])+"，", text)
    text = re.sub(r"(?i)问界\s*M(?=[0-9])", "问界诶姆", text)
    text = re.sub(r"([A-Za-z]+)([0-9]+)(?![.0-9])", lambda m: m[1]+" "+serial(m[2]), text)
    text = re.sub(r"([0-9]+)\.([0-9])万(?!\s*(?:多|余|公里|千米|英里|台|人|辆|次|[kK][mM]))", money, text)
    text = re.sub(r"[0-9]{4}(?=年|款)", lambda m: serial(m[0]), text)
    text = re.sub(r"[0-9]+(?:\.[0-9]+)?", lambda m: cn2an.an2cn(m[0]), text)
    return text

job = Path(sys.argv[1])
api = F5TTS(ckpt_file=str(base/"models/f5_model.safetensors"), vocoder_local_path=str(base/"models/vocos"), device="cuda" if torch.cuda.is_available() else "cpu")
params = load_file(str(voice/"voice.safetensors"))
model_keys = api.ema_model.state_dict().keys()
if not params or not params.keys() <= model_keys:
    raise ValueError("黑小虎音色权重与基础模型不匹配")
api.ema_model.load_state_dict(params, strict=False)
api.ema_model.eval()
for i, line in enumerate(json.loads(job.read_text(encoding="utf8"))):
    line = spoken_text(line)
    wav, sr, _ = api.infer(ref_file=str(voice/"reference.wav"),ref_text="你自己微信的同行好友，你自己社交平台的各类粉丝，你自己同行平台的各类朋友。",gen_text=line,speed=1.08,seed=204,nfe_step=48,cfg_strength=1.8)
    sf.write(job.with_name(f"tts_seg_{i:02}.wav"), finish(wav,sr), sr, subtype="PCM_24")
