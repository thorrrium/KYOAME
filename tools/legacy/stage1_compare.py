"""Compare offline playback-pipeline output against independent FFmpeg conversion."""
import argparse
from array import array
import json
import math
from pathlib import Path
import subprocess
import sys

parser = argparse.ArgumentParser()
parser.add_argument("source")
parser.add_argument("rendered")
parser.add_argument("--seek", type=float, default=0.0)
parser.add_argument("--allow-silent-tail", action="store_true",
                    help="allow up to 2000 output frames of end padding below 0.000001 amplitude")
args = parser.parse_args()
blob = Path(args.rendered).read_bytes()
assert blob[:4] == b"RIFF" and blob[8:12] == b"WAVE" and blob[36:40] == b"data"
actual = array("f", blob[44:])
command = ["ffmpeg", "-nostdin", "-v", "error", "-i", args.source]
if args.seek:
    command += ["-ss", str(args.seek)]
command += ["-ar", "48000", "-ac", "2", "-f", "f32le", "pipe:1"]
reference = array("f", subprocess.run(command, check=True, capture_output=True).stdout)
if sys.byteorder != "little":
    actual.byteswap()
    reference.byteswap()
assert all(math.isfinite(sample) for sample in actual)
length = min(len(actual), len(reference))
start, end = 4800, length - 4800
assert end > start
rms_error = math.sqrt(sum((actual[i] - reference[i]) ** 2 for i in range(start, end)) / (end - start))
maximum_error = max(abs(actual[i] - reference[i]) for i in range(start, end))
# Rubato exposes an integer output_delay; its residual fractional phase differs
# from FFmpeg's filter. Fit only a bounded +/-4-frame CONSTANT offset, then check
# the full waveform. A pitch error or a drifting clock cannot pass this check.
def error_at_shift(shift, stride=17):
    errors = 0.0
    count = 0
    for frame in range(2400, min(length // 2 - 2400, 96000), stride):
        position = frame + shift
        lower = math.floor(position)
        weight = position - lower
        for channel in (0, 1):
            expected = reference[lower * 2 + channel] * (1 - weight) + reference[(lower + 1) * 2 + channel] * weight
            errors += (actual[frame * 2 + channel] - expected) ** 2
            count += 1
    return errors / count

coarse = min((step / 4 for step in range(-16, 17)), key=error_at_shift)
shift = min((coarse + step / 40 for step in range(-10, 11) if abs(coarse + step / 40) <= 4), key=error_at_shift)
errors = 0.0
count = 0
for frame in range(2400, length // 2 - 2400):
    position = frame + shift
    lower = math.floor(position)
    weight = position - lower
    for channel in (0, 1):
        expected = reference[lower * 2 + channel] * (1 - weight) + reference[(lower + 1) * 2 + channel] * weight
        errors += (actual[frame * 2 + channel] - expected) ** 2
        count += 1
aligned_rms = math.sqrt(errors / count)
tail = actual[length:] if len(actual) > len(reference) else reference[length:]
tail_frames = len(tail) // 2
tail_peak = max(map(abs, tail), default=0.0)
result = {"source": Path(args.source).name, "seek_seconds": args.seek, "output_rate": 48000,
          "actual_frames": len(actual) // 2, "ffmpeg_frames": len(reference) // 2,
          "rms_error_vs_ffmpeg": rms_error, "max_error_vs_ffmpeg": maximum_error,
          "constant_phase_offset_frames": shift, "phase_aligned_rms_error": aligned_rms,
          "different_tail_frames": tail_frames, "different_tail_peak": tail_peak}
print(json.dumps(result, indent=2))
assert tail_frames <= 1 or (args.allow_silent_tail and tail_frames <= 2000 and tail_peak < 0.000001), "duration differs by more than one output frame; optional silent-padding allowance is bounded and must be explicit"
assert aligned_rms < 0.001, "pitch or decoded samples differ from independent conversion"
