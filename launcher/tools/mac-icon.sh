#!/bin/sh
# Makes the launcher's macOS icons from icons/source.png: the art in Apple's
# rounded square (824 px inside a 1024 px canvas, with a soft shadow), as every
# macOS app icon is drawn. Writes icon.icns and the PNGs Tauri uses on macOS
# and Linux. icon.ico and the Square*Logo files stay square for Windows.
#
# Needs ImageMagick (magick) and iconutil.
set -eu

cd "$(dirname "$0")/../src-tauri/icons"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

magick source.png -resize 824x824^ -gravity center -extent 824x824 \
	"$work/art.png"
magick -size 824x824 xc:none -fill white \
	-draw "roundrectangle 0,0 823,823 185,185" "$work/mask.png"
magick "$work/art.png" "$work/mask.png" -alpha off -compose CopyOpacity \
	-composite "$work/tile.png"
magick "$work/tile.png" -background black -shadow 40x14+0+10 \
	"$work/shadow.png"
magick -size 1024x1024 xc:none \
	\( "$work/shadow.png" \) -gravity center -geometry +0+10 -composite \
	\( "$work/tile.png" \) -gravity center -geometry +0+0 -composite \
	"$work/icon-1024.png"

set=$work/icon.iconset
mkdir "$set"
for size in 16 32 128 256 512; do
	magick "$work/icon-1024.png" -resize "${size}x${size}" \
		"$set/icon_${size}x${size}.png"
	double=$((size * 2))
	magick "$work/icon-1024.png" -resize "${double}x${double}" \
		"$set/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$set" -o icon.icns

magick "$work/icon-1024.png" -resize 512x512 icon.png
magick "$work/icon-1024.png" -resize 256x256 128x128@2x.png
magick "$work/icon-1024.png" -resize 128x128 128x128.png
magick "$work/icon-1024.png" -resize 64x64 64x64.png
magick "$work/icon-1024.png" -resize 32x32 32x32.png
