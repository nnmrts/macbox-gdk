"""flips.py DIR: per second of a recording's frames (from frames.sh), how many
frames show new content and how many repeat an older frame (2 to 8 back)
instead of continuing from the last: a picture flipping between old frames."""
import glob
import sys

from PIL import Image, ImageChops, ImageStat

d = sys.argv[1]
files = sorted(glob.glob(d + "/*.png"))
times = [float(t.strip(",")) for t in open(d + "/times.txt").read().split()]
if len(times) != len(files):
    sys.exit(f"{len(files)} frames but {len(times)} times")
ims = [Image.open(f).convert("L") for f in files]


def diff(a, b):
    return ImageStat.Stat(ImageChops.difference(a, b)).mean[0]


seconds = {}
for i in range(1, len(ims)):
    last = diff(ims[i], ims[i - 1])
    older = min((diff(ims[i], ims[j]), i - j) for j in range(max(0, i - 8), i - 1)) if i >= 2 else (999.0, 0)
    flip = last > 4 and older[0] < 1.0
    s = seconds.setdefault(int(times[i]), [0, 0, 0, set()])
    s[0] += 1
    s[1] += last > 1 and not flip
    s[2] += flip
    if flip:
        s[3].add(older[1])
for t in sorted(seconds):
    n, new, flips, back = seconds[t]
    print(f"{t:3d}s frames {n:3d} new {new:3d} flips {flips:3d}" + (f"  back by {sorted(back)}" if back else ""))
