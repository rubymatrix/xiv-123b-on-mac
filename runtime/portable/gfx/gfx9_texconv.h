/*
 * What the back ends share about texture data: the D3DFORMAT values, and the
 * conversions done on upload (16-bit formats to BGRA8, BC blocks decoded for
 * GPUs that cannot sample them). Included by gfx9_vulkan.c and gfx9_gl.c.
 */
#pragma once

#include <stdint.h>
#include <string.h>

enum {
	F_A8R8G8B8 = 21,
	F_X8R8G8B8 = 22,
	F_R5G6B5 = 23,
	F_X1R5G5B5 = 24,
	F_A1R5G5B5 = 25,
	F_A4R4G4B4 = 26,
	F_A8 = 28,
	F_X4R4G4B4 = 30,
	F_A2B10G10R10 = 31,
	F_A8B8G8R8 = 32,
	F_X8B8G8R8 = 33,
	F_G16R16 = 34,
	F_A2R10G10B10 = 35,
	F_A16B16G16R16 = 36,
	F_L8 = 50,
	F_A8L8 = 51,
	F_A4L4 = 52,
	F_V8U8 = 60,
	F_Q8W8V8U8 = 63,
	F_V16U16 = 64,
	F_D16_LOCKABLE = 70,
	F_D32 = 71,
	F_D15S1 = 73,
	F_D24S8 = 75,
	F_D24X8 = 77,
	F_D24X4S4 = 79,
	F_D16 = 80,
	F_L16 = 81,
	F_D32F_LOCKABLE = 82,
	F_D24FS8 = 83,
	F_R16F = 111,
	F_G16R16F = 112,
	F_A16B16G16R16F = 113,
	F_R32F = 114,
	F_G32R32F = 115,
	F_A32B32G32R32F = 116,
};
#define FOURCC(a, b, c, d)                                              \
	((uint32_t)(a) | ((uint32_t)(b) << 8) | ((uint32_t)(c) << 16) | \
	 ((uint32_t)(d) << 24))
#define F_DXT1 FOURCC('D', 'X', 'T', '1')
#define F_DXT2 FOURCC('D', 'X', 'T', '2')
#define F_DXT3 FOURCC('D', 'X', 'T', '3')
#define F_DXT4 FOURCC('D', 'X', 'T', '4')
#define F_DXT5 FOURCC('D', 'X', 'T', '5')
#define F_ATI1 FOURCC('A', 'T', 'I', '1')
#define F_ATI2 FOURCC('A', 'T', 'I', '2')
#define F_INTZ FOURCC('I', 'N', 'T', 'Z')
#define F_DF24 FOURCC('D', 'F', '2', '4')
#define F_DF16 FOURCC('D', 'F', '1', '6')
#define F_NULL FOURCC('N', 'U', 'L', 'L')

enum {
	CONV_NONE,
	CONV_565,
	CONV_X555,
	CONV_1555,
	CONV_4444,
	CONV_X444,
	CONV_A4L4,
	CONV_X8
};
enum { DEC_NONE, DEC_BC1, DEC_BC2, DEC_BC3, DEC_BC4, DEC_BC5 };

static uint32_t expand(uint32_t v, int bits)
{
	return bits >= 8 ? v :
			   (v << (8 - bits)) |
				   (v >> (2 * bits - 8 > 0 ? 2 * bits - 8 : 0));
}

static void convert_row(int conv, const uint8_t *s, uint8_t *d, uint32_t w)
{
	for (uint32_t x = 0; x < w; ++x) {
		uint32_t v = conv == CONV_A4L4 ?
				     s[x] :
				     (uint32_t)(s[2 * x] | (s[2 * x + 1] << 8));
		uint32_t r = 0, g = 0, b = 0, a = 255;
		switch (conv) {
		case CONV_565:
			r = expand(v >> 11, 5), g = expand((v >> 5) & 63, 6),
			b = expand(v & 31, 5);
			break;
		case CONV_X555:
			r = expand((v >> 10) & 31, 5),
			g = expand((v >> 5) & 31, 5), b = expand(v & 31, 5);
			break;
		case CONV_1555:
			r = expand((v >> 10) & 31, 5),
			g = expand((v >> 5) & 31, 5), b = expand(v & 31, 5),
			a = (v >> 15) ? 255 : 0;
			break;
		case CONV_4444:
			a = ((v >> 12) & 15) * 17, r = ((v >> 8) & 15) * 17,
			g = ((v >> 4) & 15) * 17, b = (v & 15) * 17;
			break;
		case CONV_X444:
			r = ((v >> 8) & 15) * 17, g = ((v >> 4) & 15) * 17,
			b = (v & 15) * 17;
			break;
		case CONV_A4L4:
			d[2 * x] = (uint8_t)((v & 15) * 17),
			      d[2 * x + 1] = (uint8_t)((v >> 4) * 17);
			continue;
		default:
			break;
		}
		d[4 * x] = (uint8_t)b, d[4 * x + 1] = (uint8_t)g,
		      d[4 * x + 2] = (uint8_t)r, d[4 * x + 3] = (uint8_t)a;
	}
}

/* --- BC decoding (no BC sampling on the device) --------------------------------------------------- */

/* a BC1 colour block's four colours, BGRA; three and transparent black when c0 <= c1 in BC1 */
static void bc_colors(const uint8_t *b, uint8_t pal[4][4], int bc1)
{
	uint32_t c0 = b[0] | (b[1] << 8), c1 = b[2] | (b[3] << 8);
	uint32_t r0 = expand(c0 >> 11, 5), g0 = expand((c0 >> 5) & 63, 6),
		 b0 = expand(c0 & 31, 5);
	uint32_t r1 = expand(c1 >> 11, 5), g1 = expand((c1 >> 5) & 63, 6),
		 b1 = expand(c1 & 31, 5);
	pal[0][0] = (uint8_t)b0, pal[0][1] = (uint8_t)g0,
	pal[0][2] = (uint8_t)r0, pal[0][3] = 255;
	pal[1][0] = (uint8_t)b1, pal[1][1] = (uint8_t)g1,
	pal[1][2] = (uint8_t)r1, pal[1][3] = 255;
	if (!bc1 || c0 > c1) {
		pal[2][0] = (uint8_t)((2 * b0 + b1) / 3),
		pal[2][1] = (uint8_t)((2 * g0 + g1) / 3),
		pal[2][2] = (uint8_t)((2 * r0 + r1) / 3);
		pal[3][0] = (uint8_t)((b0 + 2 * b1) / 3),
		pal[3][1] = (uint8_t)((g0 + 2 * g1) / 3),
		pal[3][2] = (uint8_t)((r0 + 2 * r1) / 3);
		pal[2][3] = pal[3][3] = 255;
	} else {
		pal[2][0] = (uint8_t)((b0 + b1) / 2),
		pal[2][1] = (uint8_t)((g0 + g1) / 2),
		pal[2][2] = (uint8_t)((r0 + r1) / 2);
		pal[2][3] = 255;
		pal[3][0] = pal[3][1] = pal[3][2] = pal[3][3] = 0;
	}
}

/* a BC3 alpha (or BC4 channel) block: eight bytes, sixteen values */
static void bc_alpha(const uint8_t *b, uint8_t out[16])
{
	uint32_t a0 = b[0], a1 = b[1], t[8] = { a0, a1 };
	if (a0 > a1)
		for (int i = 1; i < 7; ++i)
			t[i + 1] = ((7 - i) * a0 + i * a1) / 7;
	else {
		for (int i = 1; i < 5; ++i)
			t[i + 1] = ((5 - i) * a0 + i * a1) / 5;
		t[6] = 0, t[7] = 255;
	}
	uint64_t bits = 0;
	for (int i = 0; i < 6; ++i)
		bits |= (uint64_t)b[2 + i] << (8 * i);
	for (int i = 0; i < 16; ++i)
		out[i] = (uint8_t)t[(bits >> (3 * i)) & 7];
}

/* one block into a decoded image of w x h at (bx, by) blocks, vt bytes per texel */
static void bc_block(int kind, const uint8_t *b, uint8_t *img, uint32_t w,
		     uint32_t h, uint32_t bx, uint32_t by)
{
	uint8_t px[16][4];
	if (kind == DEC_BC4 || kind == DEC_BC5) {
		uint8_t r[16], g[16];
		bc_alpha(b, r);
		if (kind == DEC_BC5)
			bc_alpha(b + 8, g);
		for (int i = 0; i < 16; ++i)
			px[i][0] = r[i], px[i][1] = kind == DEC_BC5 ? g[i] : 0;
	} else {
		uint8_t pal[4][4], a[16];
		const uint8_t *c = kind == DEC_BC1 ? b : b + 8;
		bc_colors(c, pal, kind == DEC_BC1);
		uint32_t idx = c[4] | (c[5] << 8) | (c[6] << 16) |
			       ((uint32_t)c[7] << 24);
		if (kind == DEC_BC2)
			for (int i = 0; i < 16; ++i)
				a[i] = (uint8_t)(((b[i / 2] >> (4 * (i & 1))) &
						  15) *
						 17);
		else if (kind == DEC_BC3)
			bc_alpha(b, a);
		for (int i = 0; i < 16; ++i) {
			memcpy(px[i], pal[(idx >> (2 * i)) & 3], 4);
			if (kind != DEC_BC1)
				px[i][3] = a[i];
		}
	}
	uint32_t vt = kind == DEC_BC4 ? 1 : kind == DEC_BC5 ? 2 : 4;
	for (uint32_t y = 0; y < 4; ++y)
		for (uint32_t x = 0; x < 4; ++x) {
			uint32_t X = bx * 4 + x, Y = by * 4 + y;
			if (X < w && Y < h)
				memcpy(img + ((size_t)Y * w + X) * vt,
				       px[y * 4 + x], vt);
		}
}
