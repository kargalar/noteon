import os
import struct
from PIL import Image, ImageDraw, ImageFont

FONT_PATH = 'C:/Windows/Fonts/segoeuib.ttf'
BG_COLOR_HEX = '#18181B'
BG_COLOR_RGBA = (24, 24, 27, 255)

ANDROID_MIPMAP_SIZES = {
    'mdpi': 48,
    'hdpi': 72,
    'xhdpi': 96,
    'xxhdpi': 144,
    'xxxhdpi': 192,
}


def _extract_truetype_glyph_contours(font_path, char):
    """Return (x_min, y_min, x_max, y_max, contours) for `char` from a TTF file."""
    with open(font_path, 'rb') as f:
        data = f.read()

    num_tables = struct.unpack('>H', data[4:6])[0]
    tables = {}
    for i in range(num_tables):
        off = 12 + i * 16
        tag = data[off:off + 4].decode('ascii', errors='replace')
        t_off, t_len = struct.unpack('>II', data[off + 8:off + 16])
        tables[tag] = (t_off, t_len)

    head_off = tables['head'][0]
    loc_fmt = struct.unpack('>h', data[head_off + 50:head_off + 52])[0]

    # Locate glyph ID via cmap format 4
    cmap_off = tables['cmap'][0]
    num_sub = struct.unpack('>H', data[cmap_off + 2:cmap_off + 4])[0]
    gid = None
    codepoint = ord(char)
    for i in range(num_sub):
        _, _, sub_off = struct.unpack('>HHI', data[cmap_off + 4 + i * 8:cmap_off + 12 + i * 8])
        sub = cmap_off + sub_off
        fmt = struct.unpack('>H', data[sub:sub + 2])[0]
        if fmt != 4:
            continue
        seg_count = struct.unpack('>H', data[sub + 6:sub + 8])[0] // 2
        end_code = struct.unpack(f'>{seg_count}H', data[sub + 14:sub + 14 + seg_count * 2])
        start_off = sub + 16 + seg_count * 2
        start_code = struct.unpack(f'>{seg_count}H', data[start_off:start_off + seg_count * 2])
        delta_off = start_off + seg_count * 2
        id_delta = struct.unpack(f'>{seg_count}h', data[delta_off:delta_off + seg_count * 2])
        ro_off = delta_off + seg_count * 2
        id_ro = struct.unpack(f'>{seg_count}H', data[ro_off:ro_off + seg_count * 2])
        for s in range(seg_count):
            if start_code[s] <= codepoint <= end_code[s]:
                if id_ro[s] == 0:
                    gid = (codepoint + id_delta[s]) & 0xFFFF
                else:
                    ro_pos = ro_off + s * 2 + id_ro[s] + (codepoint - start_code[s]) * 2
                    gid = struct.unpack('>H', data[ro_pos:ro_pos + 2])[0]
                break
        if gid is not None:
            break

    if gid is None:
        raise ValueError(f'Character {char!r} not found in cmap of {font_path}')

    loca_off = tables['loca'][0]
    if loc_fmt == 0:
        g0, g1 = struct.unpack('>HH', data[loca_off + gid * 2:loca_off + gid * 2 + 4])
        g0 *= 2
        g1 *= 2
    else:
        g0, g1 = struct.unpack('>II', data[loca_off + gid * 4:loca_off + gid * 4 + 8])

    if g0 == g1:
        raise ValueError(f'Glyph {gid} for {char!r} has an empty outline')

    glyf_off = tables['glyf'][0] + g0
    num_contours, x_min, y_min, x_max, y_max = struct.unpack('>hhhhh', data[glyf_off:glyf_off + 10])
    if num_contours <= 0:
        raise ValueError(f'Expected simple glyph for {char!r}, got num_contours={num_contours}')

    end_pts = struct.unpack(f'>{num_contours}H', data[glyf_off + 10:glyf_off + 10 + num_contours * 2])
    pos = glyf_off + 10 + num_contours * 2
    inst_len = struct.unpack('>H', data[pos:pos + 2])[0]
    pos += 2 + inst_len

    n_pts = end_pts[-1] + 1
    flags = []
    while len(flags) < n_pts:
        fl = data[pos]
        pos += 1
        flags.append(fl)
        if fl & 8:
            rep = data[pos]
            pos += 1
            flags.extend([fl] * rep)

    xs = []
    x = 0
    for fl in flags:
        if fl & 2:
            dx = data[pos]
            pos += 1
            x += dx if (fl & 16) else -dx
        elif not (fl & 16):
            dx = struct.unpack('>h', data[pos:pos + 2])[0]
            pos += 2
            x += dx
        xs.append(x)

    ys = []
    y = 0
    for fl in flags:
        if fl & 4:
            dy = data[pos]
            pos += 1
            y += dy if (fl & 32) else -dy
        elif not (fl & 32):
            dy = struct.unpack('>h', data[pos:pos + 2])[0]
            pos += 2
            y += dy
        ys.append(y)

    contours = []
    start = 0
    for end in end_pts:
        contours.append([(xs[i], ys[i], bool(flags[i] & 1)) for i in range(start, end + 1)])
        start = end + 1

    return x_min, y_min, x_max, y_max, contours


def _glyph_to_svg_path(font_path, char, viewport=108.0, target_height=42.0):
    """Convert a TrueType glyph outline to an Android VectorDrawable pathData string."""
    x_min, y_min, x_max, y_max, contours = _extract_truetype_glyph_contours(font_path, char)
    glyph_w = x_max - x_min
    glyph_h = y_max - y_min
    scale = target_height / glyph_h
    scaled_w = glyph_w * scale
    x_offset = (viewport - scaled_w) / 2.0
    y_offset = (viewport - target_height) / 2.0

    def tx(x):
        return x_offset + (x - x_min) * scale

    def ty(y):
        return y_offset + (y_max - y) * scale

    def fmt(val):
        s = f'{val:.3f}'.rstrip('0').rstrip('.')
        return '0' if s == '-0' else s

    commands = []
    for contour in contours:
        # Rotate contour so it starts on an on-curve point (or implied midpoint)
        on_idx = next((i for i, p in enumerate(contour) if p[2]), None)
        if on_idx is not None:
            pts = contour[on_idx:] + contour[:on_idx]
        else:
            p_last = contour[-1]
            p_first = contour[0]
            mid = ((p_last[0] + p_first[0]) / 2.0, (p_last[1] + p_first[1]) / 2.0, True)
            pts = [mid] + contour

        n = len(pts)
        commands.append(f'M{fmt(tx(pts[0][0]))},{fmt(ty(pts[0][1]))}')
        i = 1
        while i < n:
            cx, cy, on_curve = pts[i]
            if on_curve:
                commands.append(f'L{fmt(tx(cx))},{fmt(ty(cy))}')
                i += 1
            else:
                nx, ny, next_on = pts[(i + 1) % n]
                if next_on:
                    commands.append(
                        f'Q{fmt(tx(cx))},{fmt(ty(cy))} {fmt(tx(nx))},{fmt(ty(ny))}'
                    )
                    i += 2
                else:
                    mx = (cx + nx) / 2.0
                    my = (cy + ny) / 2.0
                    commands.append(
                        f'Q{fmt(tx(cx))},{fmt(ty(cy))} {fmt(tx(mx))},{fmt(ty(my))}'
                    )
                    i += 1
        commands.append('Z')

    return ' '.join(commands)


def _write_text(path, content):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, 'w', encoding='utf-8', newline='\n') as f:
        f.write(content)


def _render_centered_glyph(canvas_size, target_height):
    """Render white 'n' centered optically by its rendered pixel bounding box."""
    # Probe glyph height at reference size so rendered pixel height matches target_height
    ref_size = 600
    ref_layer = Image.new('RGBA', (canvas_size, canvas_size), (0, 0, 0, 0))
    ref_draw = ImageDraw.Draw(ref_layer)
    ref_font = ImageFont.truetype(FONT_PATH, ref_size)
    ref_draw.text((200, 200), 'n', fill=(255, 255, 255, 255), font=ref_font)
    ref_bbox = ref_layer.getbbox()
    ref_height = ref_bbox[3] - ref_bbox[1]

    font_size = round(ref_size * target_height / ref_height)
    temp_size = max(canvas_size, int(target_height * 2.5))
    temp_layer = Image.new('RGBA', (temp_size, temp_size), (0, 0, 0, 0))
    temp_draw = ImageDraw.Draw(temp_layer)
    font = ImageFont.truetype(FONT_PATH, font_size)
    temp_draw.text((temp_size // 4, temp_size // 4), 'n', fill=(255, 255, 255, 255), font=font)
    bbox = temp_layer.getbbox()
    glyph_crop = temp_layer.crop(bbox)

    gw, gh = glyph_crop.size
    layer = Image.new('RGBA', (canvas_size, canvas_size), (0, 0, 0, 0))
    paste_x = (canvas_size - gw) // 2
    paste_y = (canvas_size - gh) // 2
    layer.paste(glyph_crop, (paste_x, paste_y))
    return layer


def generate_android_icons(root_dir):
    res_dir = os.path.join(root_dir, 'mobile', 'app', 'src', 'main', 'res')

    # 1. Adaptive background color
    _write_text(
        os.path.join(res_dir, 'values', 'ic_launcher_background.xml'),
        '<?xml version="1.0" encoding="utf-8"?>\n'
        '<resources>\n'
        f'    <color name="ic_launcher_background">{BG_COLOR_HEX}</color>\n'
        '</resources>\n',
    )

    # 2. Adaptive foreground & monochrome VectorDrawable
    path_data = _glyph_to_svg_path(FONT_PATH, 'n', viewport=108.0, target_height=42.0)
    _write_text(
        os.path.join(res_dir, 'drawable', 'ic_launcher_foreground.xml'),
        '<?xml version="1.0" encoding="utf-8"?>\n'
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        '    android:width="108dp"\n'
        '    android:height="108dp"\n'
        '    android:viewportWidth="108"\n'
        '    android:viewportHeight="108">\n'
        '    <path\n'
        '        android:fillColor="#FFFFFF"\n'
        f'        android:pathData="{path_data}" />\n'
        '</vector>\n',
    )

    # 3. Adaptive icon descriptors (Android 8.0+ / API 26+, monochrome for Android 13+ / API 33+)
    adaptive_xml = (
        '<?xml version="1.0" encoding="utf-8"?>\n'
        '<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">\n'
        '    <background android:drawable="@color/ic_launcher_background" />\n'
        '    <foreground android:drawable="@drawable/ic_launcher_foreground" />\n'
        '    <monochrome android:drawable="@drawable/ic_launcher_foreground" />\n'
        '</adaptive-icon>\n'
    )
    _write_text(os.path.join(res_dir, 'mipmap-anydpi-v26', 'ic_launcher.xml'), adaptive_xml)
    _write_text(os.path.join(res_dir, 'mipmap-anydpi-v26', 'ic_launcher_round.xml'), adaptive_xml)

    # 4. Legacy & round mipmap PNGs for Android 7.0-7.1 (API 24-25)
    base_size = 1024
    margin = 43  # 44dp asset inside 48dp Material legacy icon grid
    card_size = base_size - 2 * margin
    radius = 192
    glyph_layer = _render_centered_glyph(base_size, card_size * 0.58)

    # Rounded square legacy launcher icon
    square_img = Image.new('RGBA', (base_size, base_size), (0, 0, 0, 0))
    square_draw = ImageDraw.Draw(square_img)
    square_draw.rounded_rectangle(
        [margin, margin, base_size - margin, base_size - margin],
        radius=radius,
        fill=BG_COLOR_RGBA,
    )
    square_img = Image.alpha_composite(square_img, glyph_layer)

    # Circular round launcher icon
    round_img = Image.new('RGBA', (base_size, base_size), (0, 0, 0, 0))
    round_draw = ImageDraw.Draw(round_img)
    round_draw.ellipse(
        [margin, margin, base_size - margin, base_size - margin],
        fill=BG_COLOR_RGBA,
    )
    round_img = Image.alpha_composite(round_img, glyph_layer)

    for density, px_size in ANDROID_MIPMAP_SIZES.items():
        mipmap_dir = os.path.join(res_dir, f'mipmap-{density}')
        os.makedirs(mipmap_dir, exist_ok=True)
        square_img.resize((px_size, px_size), Image.Resampling.LANCZOS).save(
            os.path.join(mipmap_dir, 'ic_launcher.png'), format='PNG'
        )
        round_img.resize((px_size, px_size), Image.Resampling.LANCZOS).save(
            os.path.join(mipmap_dir, 'ic_launcher_round.png'), format='PNG'
        )

    print(f"Generated Android icons in {res_dir}")


def generate_icons():
    root_dir = os.path.dirname(os.path.dirname(__file__))
    assets_dir = os.path.join(root_dir, 'assets')
    os.makedirs(assets_dir, exist_ok=True)

    size = 1024
    img = Image.new('RGBA', (size, size), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)

    margin = 54
    radius = 210
    draw.rounded_rectangle(
        [margin, margin, size - margin, size - margin],
        radius=radius,
        fill=(24, 24, 27, 255),
        outline=(63, 63, 70, 255),
        width=16,
    )

    font = ImageFont.truetype(FONT_PATH, 600)
    bbox = font.getbbox('n')
    text_w = bbox[2] - bbox[0]
    text_h = bbox[3] - bbox[1]
    x = (size - text_w) // 2 - bbox[0]
    y = (size - text_h) // 2 - bbox[1] - 40

    draw.text((x, y), 'n', fill=(255, 255, 255, 255), font=font)

    # Save PNG
    png_path = os.path.join(assets_dir, 'icon.png')
    png_256 = img.resize((256, 256), Image.Resampling.LANCZOS)
    png_256.save(png_path, format='PNG')

    # Save multi-resolution ICO for Windows
    sizes = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]
    ico_images = [img.resize(s, Image.Resampling.LANCZOS) for s in sizes]
    ico_path = os.path.join(assets_dir, 'icon.ico')
    ico_images[-1].save(ico_path, format='ICO', sizes=sizes, append_images=ico_images[:-1])

    print(f"Generated {ico_path} and {png_path}")
    generate_android_icons(root_dir)


if __name__ == '__main__':
    generate_icons()

