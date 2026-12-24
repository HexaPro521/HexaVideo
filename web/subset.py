# Cut the icon font down to the glyphs the interface uses.
import sys
from fontTools.ttLib import TTFont
from fontTools import subset
src, dst = sys.argv[1:]
want = "\u23ee\u23f8\u25b6\u23ed\U0001f501\u25c6\u25c7\u2716\u2b07\u2b06\u266b\u21b6\u21b7"
f = TTFont(src); cm = f.getBestCmap()
print("missing:", [hex(ord(c)) for c in want if ord(c) not in cm])
s = subset.Subsetter(subset.Options()); s.populate(text=want); s.subset(f); f.save(dst)
