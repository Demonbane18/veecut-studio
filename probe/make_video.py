"""60 s, 30 fps, 1920x1080 from the tall screenshot. scroll.json has the top row of the page for each frame."""
import json, subprocess, numpy as np
from PIL import Image
page = np.asarray(Image.open("page.png").convert("RGB"))
ease = lambda u: u * u * (3 - 2 * u)
def top(t):
    if t < 9: return 0                                          # stands still
    if t < 27: return 1700 * (t - 9) / 18                       # slow: 94 px/s, 3 px a frame
    if t < 32: return 1700                                      # stands still
    if t < 33.5: return 1700 + 1700 * ease((t - 32) / 1.5)      # fast: up to 1700 px/s, 57 px a frame
    if t < 38: return 3400
    if t < 39: return 3400 + 1000 * ease(t - 38)                # a second flick, up to 50 px a frame
    if t < 44: return 4400
    if t < 48: return 2250                                      # jumps in one frame
    if t < 58: return 2250 * (1 - ease((t - 48) / 10))          # back up, up to 11 px a frame
    return 0
tops = [round(top(f / 30)) for f in range(1800)]
json.dump(tops, open("scroll.json", "w"))
p = subprocess.Popen(["ffmpeg", "-y", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "1920x1080", "-r", "30", "-i", "-",
    "-vf", "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p", "-c:v", "libx264", "-preset", "fast", "-crf", "15", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-movflags", "+faststart", "page.mp4"], stdin=subprocess.PIPE)
for y in tops: p.stdin.write(page[y:y + 1080].tobytes())
p.stdin.close(); assert p.wait() == 0
