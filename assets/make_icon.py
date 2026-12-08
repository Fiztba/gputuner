"""assets/gputuner.ico: the dial the owner chose (candidate A, 2026-12-06).

A dark rounded square; a gauge's track of 270 degrees, open at the bottom; the part
of it up to the needle in teal; a white needle. Drawn on a 96-unit grid at eight
times the size and scaled down, once per size, with heavier strokes at the small
sizes. Usage: make_icon_dial.py <out.ico> [<contact-sheet.png>]"""
import math
import sys
from PIL import Image, ImageDraw

SIZES = [16, 20, 24, 32, 40, 48, 64, 256]
BACK = (35, 39, 46, 255)
TRACK = (63, 71, 83, 255)
VALUE = (53, 194, 161, 255)
NEEDLE = (255, 255, 255, 255)
CENTRE = (48.0, 52.0)
RADIUS = 28.0
START, END, AT = 135.0, 405.0, 330.0  # degrees, clockwise from three o'clock


def point(angle, radius):
    a = math.radians(angle)
    return CENTRE[0] + radius * math.cos(a), CENTRE[1] + radius * math.sin(a)


def draw(size):
    small = size <= 24
    stroke = 11.0 if small else 9.0
    needle = 7.0 if small else 5.0
    hub = 0.0 if small else 5.5
    k = size * 8 / 96.0
    big = size * 8
    image = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    pen = ImageDraw.Draw(image)
    pen.rounded_rectangle([0, 0, big - 1, big - 1], radius=21 * k, fill=BACK)

    def arc(start, end, colour):
        outer = RADIUS + stroke / 2
        box = [(CENTRE[0] - outer) * k, (CENTRE[1] - outer) * k,
               (CENTRE[0] + outer) * k, (CENTRE[1] + outer) * k]
        pen.arc(box, start, end, fill=colour, width=round(stroke * k))
        for angle in (start, end):
            x, y = point(angle, RADIUS)
            r = stroke / 2
            pen.ellipse([(x - r) * k, (y - r) * k, (x + r) * k, (y + r) * k], fill=colour)

    arc(START, END, TRACK)
    arc(START, AT, VALUE)
    tip = point(AT, RADIUS - stroke / 2 - 3.5)
    pen.line([CENTRE[0] * k, CENTRE[1] * k, tip[0] * k, tip[1] * k], fill=NEEDLE,
             width=round(needle * k))
    for x, y in (CENTRE, tip):
        r = needle / 2
        pen.ellipse([(x - r) * k, (y - r) * k, (x + r) * k, (y + r) * k], fill=NEEDLE)
    if hub:
        pen.ellipse([(CENTRE[0] - hub) * k, (CENTRE[1] - hub) * k,
                     (CENTRE[0] + hub) * k, (CENTRE[1] + hub) * k], fill=NEEDLE)
    return image.resize((size, size), Image.LANCZOS)


images = [draw(size) for size in SIZES]
images[-1].save(sys.argv[1], format="ICO", sizes=[(s, s) for s in SIZES],
                append_images=images[:-1])
print("wrote", sys.argv[1])

if len(sys.argv) > 2:
    sheet = Image.new("RGBA", (760, 300), (243, 243, 243, 255))
    dark = Image.new("RGBA", (380, 300), (32, 32, 32, 255))
    sheet.paste(dark, (380, 0))
    # On a light and on a dark ground: the largest, and the others in a column.
    for half in (0, 380):
        sheet.alpha_composite(images[-1], (half + 12, 20))
        y = 20
        for image in images[:-1]:
            sheet.alpha_composite(image, (half + 290, y))
            y += image.size[1] + 6
    sheet.save(sys.argv[2])
    print("wrote", sys.argv[2])
