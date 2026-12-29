"""Create deterministic artificial audio for stage 1; requires existing FFmpeg."""
import argparse
import math
from pathlib import Path
import struct
import subprocess
import wave

parser = argparse.ArgumentParser()
parser.add_argument("directory", nargs="?", default="target/stage1-fixtures")
args = parser.parse_args()
root = Path(args.directory).resolve()
root.mkdir(parents=True, exist_ok=True)
wav_path = root / "tones-96k.wav"
with wav_path.open("xb") as raw:
    with wave.open(raw, "wb") as output:
        output.setnchannels(2)
        output.setsampwidth(2)
        output.setframerate(96_000)
        for second in range(12):
            block = bytearray()
            left_frequency = (440, 880, 330)[second // 4]
            right_frequency = (660, 1100, 550)[second // 4]
            for frame in range(96_000):
                time = second + frame / 96_000
                # Brief fades at each four-second boundary avoid deliberate signal clicks.
                section_time = time % 4
                fade = min(1.0, section_time / 0.01, (4 - section_time) / 0.01)
                left = round(0.2 * fade * 32767 * math.sin(math.tau * left_frequency * time))
                right = round(0.15 * fade * 32767 * math.sin(math.tau * right_frequency * time))
                block.extend(struct.pack("<hh", left, right))
            output.writeframes(block)
subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-n", "-i", str(wav_path), "-c:a", "flac", str(root / "tones-96k.flac")], check=True)
subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-n", "-i", str(wav_path), "-ar", "44100", "-c:a", "libmp3lame", "-b:a", "192k", str(root / "tones-44k1.mp3")], check=True)
print(f"Created {root}: artificial 12 s stereo WAV/FLAC 96 kHz and MP3 44.1 kHz.")
print("Left: 440 / 880 / 330 Hz; right: 660 / 1100 / 550 Hz, four seconds each.")
