#!/usr/bin/env python3
"""Generate a scene-synced English voiceover for the 28s Code Graph MCP trailer
and mux it into ~/SynologyDrive/GameDevFiles/super-desktop/code-graph{,-square}.mp4.

Run:
    uv run --with edge-tts python3 scripts/trailer/code_graph_voice.py
"""

import asyncio
import json
import os
import subprocess
import sys
from pathlib import Path

import edge_tts

ROOT = Path(__file__).resolve().parents[2]
DURATION = 28.0
VOICE_PRIMARY = "en-US-BrianNeural"
VOICE_FALLBACK = "en-US-GuyNeural"
SCRATCH = Path(
    "/home/gladimdim/.gemini/antigravity-cli/brain/"
    "9e514e34-3c9e-49d8-b211-543f4343c1c1/scratch/cg-voice"
)
OUT_DIR = Path.home() / "SynologyDrive/GameDevFiles/super-desktop"
VIDEOS = [
    OUT_DIR / "code-graph.mp4",
    OUT_DIR / "code-graph-square.mp4",
]

# (scene_index, start_sec, window_end_sec, text)
SCENES = [
    (
        0,
        0.10,
        4.05,
        "Your agent reads too much. Code Graph cuts ninety percent.",
    ),
    (
        1,
        4.35,
        9.20,
        "Zero setup. It auto-indexes locally in SQLite in four milliseconds.",
    ),
    (
        2,
        9.55,
        14.40,
        "One read-only call returns exact lines, callers, and Godot or Unity links.",
    ),
    (
        3,
        14.75,
        19.60,
        "In real work, that saved one point four million tokens — eighty-seven percent less.",
    ),
    (
        4,
        19.95,
        24.20,
        "Toggle it on desktop or mobile. Secrets stay redacted.",
    ),
    (
        5,
        24.55,
        27.85,
        "Code Graph MCP. Free in SUPER DESKTOP.",
    ),
]


def ffprobe_duration(path: Path) -> float:
    out = subprocess.check_output(
        [
            "ffprobe",
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "json",
            str(path),
        ],
        text=True,
    )
    return float(json.loads(out)["format"]["duration"])


async def synth_clip(voice: str, text: str, raw_mp3: Path) -> None:
    communicate = edge_tts.Communicate(text=text, voice=voice, rate="+12%")
    await communicate.save(str(raw_mp3))


def trim_silence(src: Path, dst: Path) -> float:
    af = (
        "silenceremove=start_periods=1:start_duration=0.04:start_threshold=-48dB,"
        "areverse,"
        "silenceremove=start_periods=1:start_duration=0.04:start_threshold=-48dB,"
        "areverse,"
        "aresample=48000"
    )
    subprocess.check_call(
        [
            "ffmpeg",
            "-y",
            "-loglevel",
            "error",
            "-i",
            str(src),
            "-af",
            af,
            "-ac",
            "1",
            "-ar",
            "48000",
            str(dst),
        ]
    )
    return ffprobe_duration(dst)


def apply_tempo(src: Path, dst: Path, tempo: float) -> float:
    subprocess.check_call(
        [
            "ffmpeg",
            "-y",
            "-loglevel",
            "error",
            "-i",
            str(src),
            "-af",
            f"atempo={tempo:.4f}",
            "-ac",
            "1",
            "-ar",
            "48000",
            str(dst),
        ]
    )
    return ffprobe_duration(dst)


async def generate_all() -> tuple[str, list[tuple[int, float, float, float, float, Path]]]:
    SCRATCH.mkdir(parents=True, exist_ok=True)
    voice = VOICE_PRIMARY
    try:
        test_mp3 = SCRATCH / "scene-0-raw.mp3"
        await synth_clip(voice, SCENES[0][3], test_mp3)
    except Exception as exc:
        print(f"Primary voice {voice} failed ({exc}); falling back to {VOICE_FALLBACK}", file=sys.stderr)
        voice = VOICE_FALLBACK
        await synth_clip(voice, SCENES[0][3], SCRATCH / "scene-0-raw.mp3")

    results = []
    for idx, start, win_end, text in SCENES:
        raw_mp3 = SCRATCH / f"scene-{idx}-raw.mp3"
        if idx > 0:
            await synth_clip(voice, text, raw_mp3)
        trimmed_wav = SCRATCH / f"scene-{idx}-trim.wav"
        dur = trim_silence(raw_mp3, trimmed_wav)
        max_dur = win_end - start
        tempo = 1.0
        final_wav = trimmed_wav
        if dur > max_dur:
            tempo = dur / max_dur
            if tempo > 1.12:
                raise SystemExit(
                    f"Scene {idx} too long: dur={dur:.2f}s > window={max_dur:.2f}s "
                    f"(needed atempo={tempo:.3f} > 1.12). Shorten script line."
                )
            final_wav = SCRATCH / f"scene-{idx}-fit.wav"
            dur = apply_tempo(trimmed_wav, final_wav, tempo)
        results.append((idx, start, dur, win_end, tempo, final_wav))
    return voice, results


def assemble_track(clips: list[tuple[int, float, float, float, float, Path]]) -> tuple[Path, Path]:
    vo_wav = SCRATCH / "code-graph-vo.wav"
    vo_m4a = SCRATCH / "code-graph-vo.m4a"

    inputs = []
    filter_parts = []
    mix_labels = []
    for i, (_idx, start, _dur, _win_end, _tempo, wav) in enumerate(clips):
        inputs.extend(["-i", str(wav)])
        delay_ms = int(round(start * 1000))
        filter_parts.append(f"[{i}:a]adelay={delay_ms}|{delay_ms},aresample=48000[a{i}]")
        mix_labels.append(f"[a{i}]")

    n = len(clips)
    chain = (
        ";".join(filter_parts)
        + f";{''.join(mix_labels)}amix=inputs={n}:duration=longest:normalize=0,"
        + "aformat=sample_rates=48000:channel_layouts=stereo,"
        + "highpass=f=75,"
        + "acompressor=threshold=-18dB:ratio=3:attack=8:release=120:makeup=2,"
        + f"apad=whole_dur={DURATION:.2f},atrim=0:{DURATION:.2f},"
        + f"afade=t=out:st={DURATION - 0.30:.2f}:d=0.30,"
        + "loudnorm=I=-15:TP=-1.5:LRA=9[out]"
    )

    subprocess.check_call(
        [
            "ffmpeg",
            "-y",
            "-loglevel",
            "error",
            *inputs,
            "-filter_complex",
            chain,
            "-map",
            "[out]",
            "-c:a",
            "pcm_s16le",
            "-ar",
            "48000",
            "-ac",
            "2",
            str(vo_wav),
        ]
    )
    subprocess.check_call(
        [
            "ffmpeg",
            "-y",
            "-loglevel",
            "error",
            "-i",
            str(vo_wav),
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-ar",
            "48000",
            "-ac",
            "2",
            str(vo_m4a),
        ]
    )
    return vo_wav, vo_m4a


def mux_video(video_path: Path, vo_wav: Path) -> None:
    tmp = video_path.with_suffix(".tmp.mp4")
    subprocess.check_call(
        [
            "ffmpeg",
            "-y",
            "-loglevel",
            "error",
            "-i",
            str(video_path),
            "-i",
            str(vo_wav),
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-c:v",
            "copy",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-movflags",
            "+faststart",
            "-shortest",
            str(tmp),
        ]
    )
    os.replace(tmp, video_path)


def main() -> None:
    voice, clips = asyncio.run(generate_all())
    print(f"Voice: {voice}")
    print(f"{'scene':>5}  {'start':>6}  {'dur':>6}  {'end':>6}  {'win_end':>7}  {'atempo':>6}")
    for idx, start, dur, win_end, tempo, _wav in clips:
        print(f"{idx:>5}  {start:>5.2f}s  {dur:>5.2f}s  {start + dur:>5.2f}s  {win_end:>6.2f}s  {tempo:>5.3f}x")
    vo_wav, vo_m4a = assemble_track(clips)
    print(f"Master VO WAV: {vo_wav} ({ffprobe_duration(vo_wav):.2f}s)")
    print(f"Master VO M4A: {vo_m4a}")
    for video in VIDEOS:
        if not video.exists():
            raise SystemExit(f"Missing video: {video}")
        mux_video(video, vo_wav)
        print(f"Muxed: {video}")


if __name__ == "__main__":
    main()
