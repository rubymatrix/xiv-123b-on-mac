/*
 * The Direct3D 9 back end on OpenGL (gfx9.h): desktop GL 4.1 core and up
 * (Linux, Windows, the Mac for testing) and GL ES 3.0 and up (Android
 * devices whose Vulkan driver is missing or broken). gfx9_vulkan.c is the
 * reference for every behaviour. Shaders are sm_glsl.c's GL and ES dialects.
 *
 * Picture orientation follows Vulkan's (sm_glsl.h): the vertex shader
 * negates y, so row 0 of every texture and target is D3D9's top row. Uploads,
 * reads, viewports and scissors need no flip; only the present flips (a
 * blit). D3D9's clockwise front faces are GL_CCW.
 *
 * Threads: the game makes its device on one thread and draws from another.
 * The context is made current on the first thread that draws (or clears,
 * presents...) and stays there. A resource call from any other thread is
 * queued and run on that thread at its next call; textures and buffers made
 * elsewhere get their GL objects on first use.
 *
 * Per draw: the program comes from a cache keyed by the two shader variants;
 * constants, client vertices and indices go into a ring buffer, fenced per
 * frame; state is set against a cache so only changes reach the driver.
 * Programs are kept on disk as program binaries (XIV_GL_CACHE).
 *
 * Settings:
 * - XIV_GL=es asks for an ES context on the desktop too.
 * - XIV_GL_DEBUG=1 logs the driver's debug messages.
 * - XIV_GL_PROF=1 logs frame times, draws and GPU time every 600 frames.
 * - XIV_GL_DUMP=<dir> writes every shader source.
 *
 * Not here yet: the upscaler, touch controls, the navmesh overlay and the
 * test plugin's HUD. sRGB reads (D3DSAMP_SRGBTEXTURE) work on sampled
 * textures where EXT_texture_sRGB_decode exists, not on render targets.
 */
#include <SDL3/SDL.h>
#include "sdl_main.h"
#include <errno.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#if defined(_WIN32)
#include <direct.h>
#endif

#include "gfx9.h"
#include "gfx9_gl_api.h"
#include "gfx9_texconv.h"
#include "sm_glsl.h"

void rt_log(const char *fmt, ...);

#define FRAMES 3
#define RING_SIZE (48u << 20)

static GlApi gl;
static SDL_GLContext g_ctx;
static SDL_Window *g_win;
static int g_vsync;
static int g_es, g_ver; /* ES context; version major * 10 + minor */
static int g_bc, g_rgtc, g_srgb_decode, g_aniso, g_border, g_clip_control,
	g_clip_dist, g_float_rt, g_half_rt, g_bgra_vertex, g_parallel,
	g_mirror_once;
static GLint g_ubo_align = 256;
static float g_max_aniso = 1;
static int g_prof, g_debug;

const uint64_t g9_window_flags = SDL_WINDOW_OPENGL;

static uint64_t now_ns(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}

static uint64_t fnv64(const void *p, size_t n)
{
	const uint8_t *b = (const uint8_t *)p;
	uint64_t h = 0xcbf29ce484222325ull;
	for (size_t i = 0; i < n; ++i)
		h = (h ^ b[i]) * 0x100000001b3ull;
	return h;
}

/* --- a map from 64-bit keys to pointers (open addressing) -------------------- */

typedef struct Map {
	uint64_t *key;
	void **val;
	uint32_t cap, n;
} Map;

static void *map_get(const Map *m, uint64_t k)
{
	if (!m->cap)
		return NULL;
	k |= 1; /* 0 marks an empty slot */
	for (uint32_t i = (uint32_t)k & (m->cap - 1);;
	     i = (i + 1) & (m->cap - 1)) {
		if (m->key[i] == k)
			return m->val[i];
		if (!m->key[i])
			return NULL;
	}
}

static void map_put(Map *m, uint64_t k, void *v)
{
	if (2 * (m->n + 1) > m->cap) {
		Map o = *m;
		m->cap = o.cap ? 2 * o.cap : 256;
		m->key = (uint64_t *)calloc(m->cap, sizeof *m->key);
		m->val = (void **)calloc(m->cap, sizeof *m->val);
		m->n = 0;
		for (uint32_t i = 0; i < o.cap; ++i)
			if (o.key[i])
				map_put(m, o.key[i], o.val[i]);
		free(o.key);
		free(o.val);
	}
	k |= 1;
	uint32_t i = (uint32_t)k & (m->cap - 1);
	while (m->key[i] && m->key[i] != k)
		i = (i + 1) & (m->cap - 1);
	if (!m->key[i])
		m->n++;
	m->key[i] = k;
	m->val[i] = v;
}

/* --- the GL thread ---------------------------------------------------------- */

/*
 * Every call that touches GL is a command run in order on the GL thread.
 * Commands carry copies of what they read from the caller (texture bytes, a
 * draw's constants and client vertices). The caller waits only for a read
 * back, g9_finish, and at present when it is more than a frame ahead.
 */
typedef struct Cmd {
	void (*fn)(void *);
	struct Cmd *next;
	uint64_t pad; /* the payload after it is 16-byte aligned */
} Cmd;

static SDL_Mutex *g_qlock;
static SDL_Condition *g_qcond, *g_qdone;
static Cmd *g_qhead, *g_qtail;
static uint64_t g_frames_in, g_frames_out; /* presents queued, presents done */
static uint64_t g_t_wait, g_t_sync,
	g_n_sync; /* the caller's waits on the GL thread (XIV_GL_PROF) */

static void *cmd_new(void (*fn)(void *), size_t payload)
{
	Cmd *c = (Cmd *)malloc(sizeof *c + payload);
	c->fn = fn, c->next = NULL;
	return c + 1;
}

static void cmd_push(void *payload)
{
	Cmd *c = (Cmd *)payload - 1;
	SDL_LockMutex(g_qlock);
	if (g_qtail)
		g_qtail->next = c;
	else
		g_qhead = c;
	g_qtail = c;
	SDL_SignalCondition(g_qcond);
	SDL_UnlockMutex(g_qlock);
}

/* a command with a pointer-sized argument and no payload of its own */
typedef struct PtrArg {
	void *p;
} PtrArg;

static void cmd_ptr(void (*fn)(void *), void *p)
{
	PtrArg *a = (PtrArg *)cmd_new(fn, sizeof *a);
	a->p = p;
	cmd_push(a);
}

/* --- formats ---------------------------------------------------------------- */

typedef struct Fmt {
	GLenum ifmt, fmt, type; /* internal format; upload format and type */
	int conv; /* CONV_*: converted on upload (16-bit formats to BGRA8) */
	int bgra; /* the upload is BGRA bytes: ES swaps them to RGBA */
	uint32_t block; /* bytes per 4x4 block as D3D lays them out, else 0 */
	uint32_t texel; /* bytes per texel as D3D lays them out */
	uint32_t vtexel; /* ... and as uploaded */
	int swizzle; /* 0 none, 1 L (rrr1), 2 AL (rrrg), 3 A (000r) */
	int depth, depth_read, stencil;
	int decode; /* DEC_*: a block format decoded on upload */
	int rt_ok, ok;
} Fmt;

static Fmt fmt_of(uint32_t f)
{
	Fmt r = { GL_RGBA8,
		  g_es ? GL_RGBA : GL_BGRA,
		  GL_UNSIGNED_BYTE,
		  CONV_NONE,
		  1,
		  0,
		  4,
		  4,
		  0,
		  0,
		  0,
		  0,
		  0,
		  1,
		  1 };
	switch (f) {
	case F_A8R8G8B8:
	case F_X8R8G8B8:
		break;
	case F_A8B8G8R8:
	case F_X8B8G8R8:
		r.fmt = GL_RGBA, r.bgra = 0;
		break;
	case F_R5G6B5:
		r.conv = CONV_565, r.texel = 2;
		break;
	case F_X1R5G5B5:
		r.conv = CONV_X555, r.texel = 2;
		break;
	case F_A1R5G5B5:
		r.conv = CONV_1555, r.texel = 2;
		break;
	case F_A4R4G4B4:
		r.conv = CONV_4444, r.texel = 2;
		break;
	case F_X4R4G4B4:
		r.conv = CONV_X444, r.texel = 2;
		break;
	case F_A8:
		r.ifmt = GL_R8, r.fmt = GL_RED, r.bgra = 0,
		r.texel = r.vtexel = 1, r.swizzle = 3, r.rt_ok = 0;
		break;
	case F_L8:
		r.ifmt = GL_R8, r.fmt = GL_RED, r.bgra = 0,
		r.texel = r.vtexel = 1, r.swizzle = 1, r.rt_ok = 0;
		break;
	case F_A8L8:
		r.ifmt = GL_RG8, r.fmt = GL_RG, r.bgra = 0,
		r.texel = r.vtexel = 2, r.swizzle = 2, r.rt_ok = 0;
		break;
	case F_A4L4:
		r.conv = CONV_A4L4, r.ifmt = GL_RG8, r.fmt = GL_RG, r.bgra = 0,
		r.texel = 1, r.vtexel = 2, r.swizzle = 2, r.rt_ok = 0;
		break;
	case F_L16:
		r.ifmt = GL_R16, r.fmt = GL_RED, r.type = GL_UNSIGNED_SHORT,
		r.bgra = 0, r.texel = r.vtexel = 2, r.swizzle = 1, r.rt_ok = 0,
		r.ok = !g_es;
		break;
	case F_V8U8:
		r.ifmt = GL_RG8_SNORM, r.fmt = GL_RG, r.type = GL_BYTE,
		r.bgra = 0, r.texel = r.vtexel = 2, r.rt_ok = 0;
		break;
	case F_Q8W8V8U8:
		r.ifmt = GL_RGBA8_SNORM, r.fmt = GL_RGBA, r.type = GL_BYTE,
		r.bgra = 0, r.rt_ok = 0;
		break;
	case F_V16U16:
		r.ifmt = GL_RG16_SNORM, r.fmt = GL_RG, r.type = GL_SHORT,
		r.bgra = 0, r.rt_ok = 0, r.ok = !g_es;
		break;
	case F_G16R16:
		r.ifmt = GL_RG16, r.fmt = GL_RG, r.type = GL_UNSIGNED_SHORT,
		r.bgra = 0, r.ok = !g_es;
		break;
	case F_A16B16G16R16:
		r.ifmt = GL_RGBA16, r.fmt = GL_RGBA, r.type = GL_UNSIGNED_SHORT,
		r.bgra = 0, r.texel = r.vtexel = 8, r.ok = !g_es;
		break;
	case F_A2B10G10R10:
		r.ifmt = GL_RGB10_A2, r.fmt = GL_RGBA,
		r.type = GL_UNSIGNED_INT_2_10_10_10_REV, r.bgra = 0;
		break;
	case F_A2R10G10B10:
		r.ifmt = GL_RGB10_A2, r.fmt = GL_BGRA,
		r.type = GL_UNSIGNED_INT_2_10_10_10_REV, r.bgra = 0,
		r.ok = !g_es;
		break;
	case F_R16F:
		r.ifmt = GL_R16F, r.fmt = GL_RED, r.type = GL_HALF_FLOAT,
		r.bgra = 0, r.texel = r.vtexel = 2, r.rt_ok = g_half_rt;
		break;
	case F_G16R16F:
		r.ifmt = GL_RG16F, r.fmt = GL_RG, r.type = GL_HALF_FLOAT,
		r.bgra = 0, r.rt_ok = g_half_rt;
		break;
	case F_A16B16G16R16F:
		r.ifmt = GL_RGBA16F, r.fmt = GL_RGBA, r.type = GL_HALF_FLOAT,
		r.bgra = 0, r.texel = r.vtexel = 8, r.rt_ok = g_half_rt;
		break;
	case F_R32F:
		r.ifmt = GL_R32F, r.fmt = GL_RED, r.type = GL_FLOAT, r.bgra = 0,
		r.rt_ok = g_float_rt;
		break;
	case F_G32R32F:
		r.ifmt = GL_RG32F, r.fmt = GL_RG, r.type = GL_FLOAT, r.bgra = 0,
		r.texel = r.vtexel = 8, r.rt_ok = g_float_rt;
		break;
	case F_A32B32G32R32F:
		r.ifmt = GL_RGBA32F, r.fmt = GL_RGBA, r.type = GL_FLOAT,
		r.bgra = 0, r.texel = r.vtexel = 16, r.rt_ok = g_float_rt;
		break;
	case F_DXT1:
		r.ifmt = GL_COMPRESSED_RGBA_S3TC_DXT1_EXT, r.block = 8,
		r.decode = g_bc ? DEC_NONE : DEC_BC1;
		break;
	case F_DXT2:
	case F_DXT3:
		r.ifmt = GL_COMPRESSED_RGBA_S3TC_DXT3_EXT, r.block = 16,
		r.decode = g_bc ? DEC_NONE : DEC_BC2;
		break;
	case F_DXT4:
	case F_DXT5:
		r.ifmt = GL_COMPRESSED_RGBA_S3TC_DXT5_EXT, r.block = 16,
		r.decode = g_bc ? DEC_NONE : DEC_BC3;
		break;
	case F_ATI1:
		r.ifmt = GL_COMPRESSED_RED_RGTC1, r.block = 8,
		r.decode = g_rgtc ? DEC_NONE : DEC_BC4;
		break;
	case F_ATI2:
		r.ifmt = GL_COMPRESSED_RG_RGTC2, r.block = 16,
		r.decode = g_rgtc ? DEC_NONE : DEC_BC5;
		break;
	case F_D16:
	case F_D16_LOCKABLE:
	case F_D32:
	case F_D32F_LOCKABLE:
	case F_D24X8:
		r.ifmt = GL_DEPTH_COMPONENT32F, r.fmt = GL_DEPTH_COMPONENT,
		r.type = GL_FLOAT, r.bgra = 0, r.depth = 1;
		break;
	case F_D24S8:
	case F_D24FS8:
	case F_D24X4S4:
	case F_D15S1:
		r.ifmt = GL_DEPTH32F_STENCIL8, r.fmt = GL_DEPTH_STENCIL,
		r.type = GL_FLOAT_32_UNSIGNED_INT_24_8_REV, r.bgra = 0,
		r.depth = r.stencil = 1;
		break;
	case F_INTZ:
		r.ifmt = GL_DEPTH32F_STENCIL8, r.fmt = GL_DEPTH_STENCIL,
		r.type = GL_FLOAT_32_UNSIGNED_INT_24_8_REV, r.bgra = 0,
		r.depth = r.stencil = r.depth_read = 1;
		break;
	case F_DF24:
	case F_DF16:
		r.ifmt = GL_DEPTH_COMPONENT32F, r.fmt = GL_DEPTH_COMPONENT,
		r.type = GL_FLOAT, r.bgra = 0, r.depth = r.depth_read = 1;
		break;
	default:
		break;
	}
	if (r.block)
		r.texel = 0, r.rt_ok = 0, r.bgra = 0;
	if (r.decode) {
		r.ifmt = r.decode == DEC_BC4 ? GL_R8 :
			 r.decode == DEC_BC5 ? GL_RG8 :
					       GL_RGBA8;
		r.fmt = r.decode == DEC_BC4 ? GL_RED :
			r.decode == DEC_BC5 ? GL_RG :
			g_es		    ? GL_RGBA :
					      GL_BGRA;
		r.type = GL_UNSIGNED_BYTE;
		r.bgra = r.decode < DEC_BC4;
		r.vtexel = r.decode == DEC_BC4 ? 1 :
			   r.decode == DEC_BC5 ? 2 :
						 4;
	}
	if (r.conv && r.conv != CONV_A4L4)
		r.fmt = g_es ? GL_RGBA : GL_BGRA, r.vtexel = 4;
	return r;
}

static int format_listed(uint32_t f, int use)
{
	switch (f) {
	case F_A8R8G8B8:
	case F_X8R8G8B8:
	case F_A8B8G8R8:
	case F_X8B8G8R8:
	case F_R5G6B5:
	case F_X1R5G5B5:
	case F_A1R5G5B5:
	case F_A4R4G4B4:
	case F_A2B10G10R10:
	case F_A2R10G10B10:
	case F_G16R16:
	case F_A16B16G16R16:
	case F_R16F:
	case F_G16R16F:
	case F_A16B16G16R16F:
	case F_R32F:
	case F_G32R32F:
	case F_A32B32G32R32F:
		return use != G9_USE_DEPTH;
	case F_A8:
	case F_L8:
	case F_A8L8:
	case F_A4L4:
	case F_L16:
	case F_V8U8:
	case F_Q8W8V8U8:
	case F_V16U16:
	case F_DXT1:
	case F_DXT2:
	case F_DXT3:
	case F_DXT4:
	case F_DXT5:
	case F_ATI1:
	case F_ATI2:
	case F_X4R4G4B4:
		return use == G9_USE_SAMPLE;
	case F_D16:
	case F_D16_LOCKABLE:
	case F_D32:
	case F_D24X8:
	case F_D24S8:
	case F_D24FS8:
	case F_D32F_LOCKABLE:
	case F_INTZ:
	case F_DF24:
	case F_DF16:
		return use == G9_USE_DEPTH || use == G9_USE_SAMPLE;
	case F_NULL:
		return use == G9_USE_RT;
	default:
		return 0;
	}
}

int g9_format_ok(uint32_t f, int use)
{
	if (!format_listed(f, use))
		return 0;
	if (!g_ctx || f == F_NULL)
		return 1;
	Fmt m = fmt_of(f);
	if (!m.ok)
		return 0;
	return use == G9_USE_RT ? m.rt_ok : 1;
}

/* --- textures ----------------------------------------------------------------- */

struct G9Tex {
	int type, use;
	uint32_t fmt, w, h, d, levels;
	Fmt f;
	GLuint id;
	GLenum target;
	int srgb; /* made with an sRGB internal format (decode chosen per sampler) */
	int made;
	GLuint fbo; /* for reads, blits and fills of level 0, face 0 */
};

struct G9Buf {
	uint32_t size;
	GLuint id;
};

typedef struct Variant {
	uint64_t key;
	struct Shd *shd;
} Variant;

struct G9Shader {
	uint32_t *tokens, ntokens;
	SmInfo info;
	uint64_t content;
	Variant *var;
	uint32_t nvar, capvar;
};

static void level_dims(const G9Tex *t, uint32_t level, uint32_t *w, uint32_t *h,
		       uint32_t *d)
{
	*w = t->w >> level ? t->w >> level : 1;
	*h = (t->type == G9_TEX_CUBE ? t->w : t->h) >> level;
	if (!*h)
		*h = 1;
	*d = t->type == G9_TEX_3D ? (t->d >> level ? t->d >> level : 1) : 1;
}

/* the units draws use: 0-15 pixel, 16-19 vertex; 20 binds for uploads */
#define UNIT_SCRATCH 20
static struct {
	GLenum target;
	GLuint id, samp;
} g_unit[24];
static int g_active_unit = -1;

static void active_unit(int u)
{
	if (g_active_unit != u)
		gl.ActiveTexture(GL_TEXTURE0 + u), g_active_unit = u;
}

static void bind_scratch(G9Tex *t)
{
	active_unit(UNIT_SCRATCH);
	gl.BindTexture(t->target, t->id);
	g_unit[UNIT_SCRATCH].target = t->target;
	g_unit[UNIT_SCRATCH].id = t->id;
}

static void tex_make(G9Tex *t)
{
	if (t->made)
		return;
	t->made = 1;
	if (t->fmt == F_NULL || !t->f.ok)
		return;
	t->target = t->type == G9_TEX_CUBE ? GL_TEXTURE_CUBE_MAP :
		    t->type == G9_TEX_3D   ? GL_TEXTURE_3D :
					     GL_TEXTURE_2D;
	GLenum ifmt = t->f.ifmt;
	if (ifmt == GL_RGBA8 && !t->f.decode && !t->f.conv &&
	    t->use == G9_USE_SAMPLE && g_srgb_decode)
		ifmt = GL_SRGB8_ALPHA8, t->srgb = 1;
	gl.GenTextures(1, &t->id);
	bind_scratch(t);
	gl.TexParameteri(t->target, GL_TEXTURE_MAX_LEVEL, (GLint)t->levels - 1);
	uint32_t w, h, d;
	level_dims(t, 0, &w, &h, &d);
	if (t->type == G9_TEX_3D) {
		if (gl.TexStorage3D)
			gl.TexStorage3D(t->target, (GLsizei)t->levels, ifmt,
					(GLsizei)w, (GLsizei)h, (GLsizei)d);
		else
			for (uint32_t l = 0; l < t->levels; ++l) {
				level_dims(t, l, &w, &h, &d);
				gl.TexImage3D(t->target, (GLint)l, (GLint)ifmt,
					      (GLsizei)w, (GLsizei)h,
					      (GLsizei)d, 0, t->f.fmt,
					      t->f.type, NULL);
			}
	} else if (gl.TexStorage2D) {
		gl.TexStorage2D(t->target, (GLsizei)t->levels, ifmt, (GLsizei)w,
				(GLsizei)h);
	} else {
		for (uint32_t l = 0; l < t->levels; ++l) {
			level_dims(t, l, &w, &h, &d);
			for (int face = 0;
			     face < (t->type == G9_TEX_CUBE ? 6 : 1); ++face) {
				GLenum tg =
					t->type == G9_TEX_CUBE ?
						GL_TEXTURE_CUBE_MAP_POSITIVE_X +
							(GLenum)face :
						t->target;
				if (t->f.block && !t->f.decode)
					gl.CompressedTexImage2D(
						tg, (GLint)l, ifmt, (GLsizei)w,
						(GLsizei)h, 0,
						(GLsizei)(((w + 3) / 4) *
							  ((h + 3) / 4) *
							  t->f.block),
						NULL);
				else
					gl.TexImage2D(tg, (GLint)l, (GLint)ifmt,
						      (GLsizei)w, (GLsizei)h, 0,
						      t->f.fmt, t->f.type,
						      NULL);
			}
		}
	}
	if (t->use == G9_USE_SAMPLE) {
		static const GLint swz[4][4] = {
			{ GL_RED, 0x1904, 0x1905, 0x1906 }, /* identity */
			{ GL_RED, GL_RED, GL_RED, GL_ONE },
			{ GL_RED, GL_RED, GL_RED, 0x1904 /* GREEN */ },
			{ GL_ZERO, GL_ZERO, GL_ZERO, GL_RED },
		};
		const GLint *s = swz[t->f.swizzle & 3];
		int no_alpha = t->fmt == F_X8R8G8B8 || t->fmt == F_X8B8G8R8 ||
			       t->fmt == F_X1R5G5B5 || t->fmt == F_X4R4G4B4;
		if (t->f.swizzle || no_alpha) {
			gl.TexParameteri(t->target, GL_TEXTURE_SWIZZLE_R, s[0]);
			gl.TexParameteri(t->target, GL_TEXTURE_SWIZZLE_G, s[1]);
			gl.TexParameteri(t->target, GL_TEXTURE_SWIZZLE_B, s[2]);
			gl.TexParameteri(t->target, GL_TEXTURE_SWIZZLE_A,
					 no_alpha ? GL_ONE : s[3]);
		}
	}
}

G9Tex *g9_tex_create(int type, uint32_t fmt, uint32_t w, uint32_t h, uint32_t d,
		     uint32_t levels, int use)
{
	if (!g_ctx)
		return NULL;
	G9Tex *t = (G9Tex *)calloc(1, sizeof *t);
	t->type = type, t->use = use, t->fmt = fmt, t->w = w ? w : 1,
	t->h = h ? h : 1, t->d = d ? d : 1;
	t->f = fmt_of(fmt);
	uint32_t maxl = 1;
	for (uint32_t s = t->w > t->h ? t->w : t->h; s > 1; s >>= 1)
		maxl++;
	t->levels = levels && levels <= maxl ? levels : maxl;
	return t;
}

static void fbo_forget(G9Tex *t);

static G9Tex *g_rt[G9_MAX_RT];
static uint8_t g_rt_face[G9_MAX_RT], g_rt_level[G9_MAX_RT];
static G9Tex *g_ds;
static int g_targets_dirty = 1;

static void tex_free_now(void *p)
{
	G9Tex *t = (G9Tex *)((PtrArg *)p)->p;
	for (int i = 0; i < G9_MAX_RT; ++i)
		if (g_rt[i] == t)
			g_rt[i] = NULL, g_targets_dirty = 1;
	if (g_ds == t)
		g_ds = NULL, g_targets_dirty = 1;
	fbo_forget(t);
	for (int u = 0; u < 24; ++u)
		if (g_unit[u].id == t->id && t->id)
			g_unit[u].id = 0, g_unit[u].target = 0;
	if (t->id)
		gl.DeleteTextures(1, &t->id);
	free(t);
}

/* BGRA bytes to RGBA in place (ES has no BGRA upload) */
static void swap_rb(uint8_t *p, size_t texels)
{
	for (size_t i = 0; i < texels; ++i) {
		uint8_t b = p[4 * i];
		p[4 * i] = p[4 * i + 2];
		p[4 * i + 2] = b;
	}
}

typedef struct Upload {
	G9Tex *t;
	uint32_t face, level, x, y, z, w, h, d, pitch, slice;
	uint8_t data[];
} Upload;

static void upload_now(G9Tex *t, uint32_t face, uint32_t level, uint32_t x,
		       uint32_t y, uint32_t z, uint32_t w, uint32_t h,
		       uint32_t d, const void *src, uint32_t pitch,
		       uint32_t slice);

static void upload_op(void *p)
{
	Upload *u = (Upload *)p;
	upload_now(u->t, u->face, u->level, u->x, u->y, u->z, u->w, u->h, u->d,
		   u->data, u->pitch, u->slice);
}

static uint8_t *scratch(size_t n)
{
	static uint8_t *buf;
	static size_t cap;
	if (n > cap) {
		free(buf);
		cap = n + (n >> 1);
		buf = (uint8_t *)malloc(cap);
	}
	return buf;
}

static void upload_now(G9Tex *t, uint32_t face, uint32_t level, uint32_t x,
		       uint32_t y, uint32_t z, uint32_t w, uint32_t h,
		       uint32_t d, const void *src, uint32_t pitch,
		       uint32_t slice)
{
	tex_make(t);
	if (!t->id)
		return;
	uint32_t lw, lh, ld;
	level_dims(t, level, &lw, &lh, &ld);
	if (x + w > lw || y + h > lh) {
		w = x < lw ? lw - x : 0;
		h = y < lh ? lh - y : 0;
	}
	if (!w || !h)
		return;
	bind_scratch(t);
	GLenum tg = t->type == G9_TEX_CUBE ?
			    GL_TEXTURE_CUBE_MAP_POSITIVE_X + face :
			    t->target;
	gl.PixelStorei(GL_UNPACK_ALIGNMENT, 1);
	if (t->f.block && !t->f.decode) {
		/* whole blocks; a copy not a multiple of four reaches the level's edge */
		uint32_t rows = (h + 3) / 4, row = ((w + 3) / 4) * t->f.block;
		uint32_t cw = (w + 3) & ~3u, ch = (h + 3) & ~3u;
		if (x + cw > lw)
			cw = lw - x;
		if (y + ch > lh)
			ch = lh - y;
		const uint8_t *p = (const uint8_t *)src;
		if (pitch != row) {
			uint8_t *o = scratch((size_t)rows * row);
			for (uint32_t r = 0; r < rows; ++r)
				memcpy(o + (size_t)r * row,
				       p + (size_t)r * pitch, row);
			p = o;
		}
		gl.PixelStorei(GL_UNPACK_ROW_LENGTH, 0);
		gl.CompressedTexSubImage2D(tg, (GLint)level, (GLint)x, (GLint)y,
					   (GLsizei)cw, (GLsizei)ch, t->f.ifmt,
					   (GLsizei)(rows * row), p);
		return;
	}
	uint32_t vrow = w * t->f.vtexel;
	int direct = !t->f.decode && !t->f.conv && !(g_es && t->f.bgra) &&
		     t->f.texel && pitch % t->f.texel == 0 &&
		     (d == 1 || slice % pitch == 0);
	const uint8_t *p;
	if (direct) {
		p = (const uint8_t *)src;
		gl.PixelStorei(GL_UNPACK_ROW_LENGTH,
			       (GLint)(pitch / t->f.texel));
		gl.PixelStorei(GL_UNPACK_IMAGE_HEIGHT,
			       d > 1 ? (GLint)(slice / pitch) : 0);
	} else {
		uint8_t *o = scratch((size_t)vrow * h * d);
		for (uint32_t k = 0; k < d; ++k) {
			const uint8_t *s0 =
				(const uint8_t *)src + (size_t)k * slice;
			uint8_t *o0 = o + (size_t)k * vrow * h;
			if (t->f.decode) {
				for (uint32_t by = 0; by < (h + 3) / 4; ++by)
					for (uint32_t bx = 0; bx < (w + 3) / 4;
					     ++bx)
						bc_block(
							t->f.decode,
							s0 + (size_t)by * pitch +
								(size_t)bx *
									t->f.block,
							o0, w, h, bx, by);
			} else {
				for (uint32_t r = 0; r < h; ++r) {
					const uint8_t *s =
						s0 + (size_t)r * pitch;
					uint8_t *dr = o0 + (size_t)r * vrow;
					if (t->f.conv)
						convert_row(t->f.conv, s, dr,
							    w);
					else
						memcpy(dr, s, vrow);
				}
			}
			if (g_es && t->f.bgra)
				swap_rb(o0, (size_t)w * h);
		}
		p = o;
		gl.PixelStorei(GL_UNPACK_ROW_LENGTH, 0);
		gl.PixelStorei(GL_UNPACK_IMAGE_HEIGHT, 0);
	}
	if (t->type == G9_TEX_3D)
		gl.TexSubImage3D(tg, (GLint)level, (GLint)x, (GLint)y, (GLint)z,
				 (GLsizei)w, (GLsizei)h, (GLsizei)d, t->f.fmt,
				 t->f.type, p);
	else
		gl.TexSubImage2D(tg, (GLint)level, (GLint)x, (GLint)y,
				 (GLsizei)w, (GLsizei)h, t->f.fmt, t->f.type,
				 p);
	gl.PixelStorei(GL_UNPACK_ROW_LENGTH, 0);
	gl.PixelStorei(GL_UNPACK_IMAGE_HEIGHT, 0);
}

static void gen_mips_op(void *p)
{
	G9Tex *t = (G9Tex *)((PtrArg *)p)->p;
	tex_make(t);
	if (!t->id)
		return;
	bind_scratch(t);
	gl.GenerateMipmap(t->target);
}

/* --- framebuffers ------------------------------------------------------------- */

typedef struct FbKey {
	G9Tex *rt[G9_MAX_RT];
	uint8_t face[G9_MAX_RT], level[G9_MAX_RT];
	G9Tex *ds;
} FbKey;

typedef struct FbEnt {
	FbKey k;
	GLuint fbo;
} FbEnt;

static FbEnt *g_fbs;
static uint32_t g_nfbs, g_capfbs;
static GLuint g_bound_fbo = (GLuint)-1;

static void bind_draw_fbo(GLuint f)
{
	if (g_bound_fbo != f)
		gl.BindFramebuffer(GL_DRAW_FRAMEBUFFER, f), g_bound_fbo = f;
}

static void attach(GLenum point, G9Tex *t, uint32_t face, uint32_t level)
{
	if (t->type == G9_TEX_CUBE)
		gl.FramebufferTexture2D(GL_DRAW_FRAMEBUFFER, point,
					GL_TEXTURE_CUBE_MAP_POSITIVE_X + face,
					t->id, (GLint)level);
	else if (t->type == G9_TEX_3D)
		gl.FramebufferTextureLayer(GL_DRAW_FRAMEBUFFER, point, t->id,
					   (GLint)level, 0);
	else
		gl.FramebufferTexture2D(GL_DRAW_FRAMEBUFFER, point,
					GL_TEXTURE_2D, t->id, (GLint)level);
}

static GLuint fbo_get(const FbKey *k)
{
	for (uint32_t i = 0; i < g_nfbs; ++i)
		if (!memcmp(&g_fbs[i].k, k, sizeof *k))
			return g_fbs[i].fbo;
	GLuint f;
	gl.GenFramebuffers(1, &f);
	bind_draw_fbo(f);
	GLenum bufs[G9_MAX_RT];
	int nb = 0;
	for (int i = 0; i < G9_MAX_RT; ++i) {
		bufs[i] = GL_NONE;
		G9Tex *t = k->rt[i];
		if (!t)
			continue;
		tex_make(t);
		if (!t->id || t->f.depth)
			continue;
		attach(GL_COLOR_ATTACHMENT0 + (GLenum)i, t, k->face[i],
		       k->level[i]);
		bufs[i] = GL_COLOR_ATTACHMENT0 + (GLenum)i;
		nb = i + 1;
	}
	gl.DrawBuffers(nb ? nb : 1, bufs);
	if (k->ds) {
		tex_make(k->ds);
		if (k->ds->id)
			attach(k->ds->f.stencil ? GL_DEPTH_STENCIL_ATTACHMENT :
						  GL_DEPTH_ATTACHMENT,
			       k->ds, 0, 0);
	}
	GLenum st = gl.CheckFramebufferStatus(GL_DRAW_FRAMEBUFFER);
	if (st != GL_FRAMEBUFFER_COMPLETE) {
		static int told;
		if (told++ < 8)
			rt_log("[gfx9] framebuffer incomplete (%04x): rt0 format %u, depth format %u\n",
			       st, k->rt[0] ? k->rt[0]->fmt : 0,
			       k->ds ? k->ds->fmt : 0);
	}
	if (g_nfbs == g_capfbs) {
		g_capfbs = g_capfbs ? 2 * g_capfbs : 64;
		g_fbs = (FbEnt *)realloc(g_fbs, g_capfbs * sizeof *g_fbs);
	}
	g_fbs[g_nfbs++] = (FbEnt){ *k, f };
	return f;
}

static void fbo_forget(G9Tex *t)
{
	for (uint32_t i = 0; i < g_nfbs;) {
		int uses = g_fbs[i].k.ds == t;
		for (int j = 0; j < G9_MAX_RT; ++j)
			uses |= g_fbs[i].k.rt[j] == t;
		if (uses) {
			if (g_bound_fbo == g_fbs[i].fbo)
				g_bound_fbo = (GLuint)-1;
			gl.DeleteFramebuffers(1, &g_fbs[i].fbo);
			g_fbs[i] = g_fbs[--g_nfbs];
		} else
			++i;
	}
}

/* a framebuffer of one level and face of t, for reads and blits */
static GLuint fbo_one(G9Tex *t, uint32_t face, uint32_t level)
{
	FbKey k;
	memset(&k, 0, sizeof k);
	if (t->f.depth)
		k.ds = t;
	else
		k.rt[0] = t, k.face[0] = (uint8_t)face,
		k.level[0] = (uint8_t)level;
	return fbo_get(&k);
}

static void do_set_targets(G9Tex *const color[G9_MAX_RT],
			   const uint8_t face[G9_MAX_RT],
			   const uint8_t level[G9_MAX_RT], G9Tex *depth)
{
	for (int i = 0; i < G9_MAX_RT; ++i)
		g_rt[i] = color[i], g_rt_face[i] = face[i],
		g_rt_level[i] = level[i];
	g_ds = depth;
	g_targets_dirty = 1;
}

static uint32_t g_fb_w, g_fb_h;

/* binds the targets' framebuffer; 0 when nothing can be drawn to */
static int bind_targets(void)
{
	if (!g_targets_dirty)
		return 1;
	FbKey k;
	memset(&k, 0, sizeof k);
	int any = 0;
	g_fb_w = g_fb_h = 0xFFFFFFFFu;
	for (int i = 0; i < G9_MAX_RT; ++i) {
		G9Tex *t = g_rt[i];
		if (!t || t->fmt == F_NULL || t->f.depth)
			continue;
		k.rt[i] = t, k.face[i] = g_rt_face[i],
		k.level[i] = g_rt_level[i];
		uint32_t w, h, d;
		level_dims(t, g_rt_level[i], &w, &h, &d);
		g_fb_w = w < g_fb_w ? w : g_fb_w;
		g_fb_h = h < g_fb_h ? h : g_fb_h;
		any = 1;
	}
	if (g_ds && g_ds->f.depth) {
		k.ds = g_ds;
		g_fb_w = g_ds->w < g_fb_w ? g_ds->w : g_fb_w;
		g_fb_h = g_ds->h < g_fb_h ? g_ds->h : g_fb_h;
		any = 1;
	}
	if (!any)
		return 0;
	bind_draw_fbo(fbo_get(&k));
	g_targets_dirty = 0;
	return 1;
}

/* --- state, set against what the driver has ------------------------------------- */

static struct {
	int valid;
	int scissor_on;
	GLint sc[4];
	GLint vp[4];
	float zr[2];
	uint8_t mask[G9_MAX_RT];
	int zwrite;
	GLuint swrite;
	int blend, ztest, stest, cull, poly_off, fill_line;
	GLenum bsrc, bdst, bsrc_a, bdst_a, bop, bop_a;
	uint32_t bcolor;
	GLenum zfunc, cull_face;
	GLenum sfunc[2], sop[2][3];
	GLint sref;
	GLuint sread;
	float bias[2];
	GLuint prog;
	GLuint ubo[3];
	uint32_t ubo_off[3];
} g_st;

static void st_enable(GLenum cap, int on, int *cache)
{
	if (g_st.valid && *cache == on)
		return;
	*cache = on;
	(on ? gl.Enable : gl.Disable)(cap);
}

static void st_scissor(int on, GLint x, GLint y, GLint w, GLint h)
{
	st_enable(GL_SCISSOR_TEST, on, &g_st.scissor_on);
	if (on && (!g_st.valid || g_st.sc[0] != x || g_st.sc[1] != y ||
		   g_st.sc[2] != w || g_st.sc[3] != h)) {
		gl.Scissor(x, y, w, h);
		g_st.sc[0] = x, g_st.sc[1] = y, g_st.sc[2] = w, g_st.sc[3] = h;
	}
}

static void st_masks_all(void)
{
	for (int i = 0; i < G9_MAX_RT; ++i)
		g_st.mask[i] =
			0xFF; /* not a mask a draw sets: forces it next time */
	gl.ColorMask(1, 1, 1, 1);
	gl.DepthMask(1);
	g_st.zwrite = 1;
	gl.StencilMask(0xFF);
	g_st.swrite = 0xFF;
}

/* --- clears, StretchRect and ColorFill ------------------------------------------- */

static void do_clear(uint32_t nrects, const int32_t *rects, uint32_t flags,
		     uint32_t color, float z, uint32_t stencil,
		     const G9Viewport *vp, const int32_t *scissor)
{
	if (!g_ds)
		flags &= 1;
	else if (!g_ds->f.stencil)
		flags &= 3;
	if (!flags || !bind_targets())
		return;
	GLbitfield bits = 0;
	if (flags & 1) {
		bits |= GL_COLOR_BUFFER_BIT;
		gl.ClearColor(((color >> 16) & 255) / 255.0f,
			      ((color >> 8) & 255) / 255.0f,
			      (color & 255) / 255.0f, (color >> 24) / 255.0f);
	}
	if (flags & 2)
		bits |= GL_DEPTH_BUFFER_BIT, gl.ClearDepthf(z);
	if (flags & 4)
		bits |= GL_STENCIL_BUFFER_BIT, gl.ClearStencil((GLint)stencil);
	st_masks_all();
	int32_t one[4] = { (int32_t)vp->x, (int32_t)vp->y,
			   (int32_t)(vp->x + vp->w), (int32_t)(vp->y + vp->h) };
	const int32_t *rs = nrects ? rects : one;
	uint32_t n = nrects ? nrects : 1;
	for (uint32_t i = 0; i < n; ++i) {
		int32_t l = rs[4 * i], t = rs[4 * i + 1], r = rs[4 * i + 2],
			b = rs[4 * i + 3];
		if (l < (int32_t)vp->x)
			l = (int32_t)vp->x;
		if (t < (int32_t)vp->y)
			t = (int32_t)vp->y;
		if (r > (int32_t)(vp->x + vp->w))
			r = (int32_t)(vp->x + vp->w);
		if (b > (int32_t)(vp->y + vp->h))
			b = (int32_t)(vp->y + vp->h);
		if (scissor) {
			l = l > scissor[0] ? l : scissor[0];
			t = t > scissor[1] ? t : scissor[1];
			r = r < scissor[2] ? r : scissor[2];
			b = b < scissor[3] ? b : scissor[3];
		}
		l = l > 0 ? l : 0, t = t > 0 ? t : 0;
		r = r < (int32_t)g_fb_w ? r : (int32_t)g_fb_w;
		b = b < (int32_t)g_fb_h ? b : (int32_t)g_fb_h;
		if (r <= l || b <= t)
			continue;
		int whole = l == 0 && t == 0 && r == (int32_t)g_fb_w &&
			    b == (int32_t)g_fb_h;
		st_scissor(!whole, l, t, r - l, b - t);
		gl.Clear(bits);
	}
}

static void do_stretch(G9Tex *src, uint32_t sface, uint32_t slevel,
		       const int32_t sr[4], G9Tex *dst, uint32_t dface,
		       uint32_t dlevel, const int32_t dr[4], int linear)
{
	tex_make(src);
	tex_make(dst);
	if (!src->id || !dst->id)
		return;
	uint32_t sw, sh, sd, dw, dh, dd;
	level_dims(src, slevel, &sw, &sh, &sd);
	level_dims(dst, dlevel, &dw, &dh, &dd);
	int32_t s[4] = { 0, 0, (int32_t)sw, (int32_t)sh },
		d[4] = { 0, 0, (int32_t)dw, (int32_t)dh };
	if (sr)
		memcpy(s, sr, sizeof s);
	if (dr)
		memcpy(d, dr, sizeof d);
	if (src == dst && slevel == dlevel && sface == dface)
		return;
	int same = s[2] - s[0] == d[2] - d[0] && s[3] - s[1] == d[3] - d[1] &&
		   src->f.ifmt == dst->f.ifmt;
	if (!same && (src->f.depth || src->f.block || dst->f.block))
		return; /* depth and block copies are same size and format only */
	if (same && gl.CopyImageSubData && (src->f.block || !src->f.depth)) {
		GLenum st = src->target, dt = dst->target;
		gl.CopyImageSubData(src->id, st, (GLint)slevel, s[0], s[1],
				    src->type == G9_TEX_CUBE ? (GLint)sface : 0,
				    dst->id, dt, (GLint)dlevel, d[0], d[1],
				    dst->type == G9_TEX_CUBE ? (GLint)dface : 0,
				    s[2] - s[0], s[3] - s[1], 1);
		return;
	}
	if (src->f.block)
		return;
	GLuint rf = fbo_one(src, sface, slevel),
	       df = fbo_one(dst, dface, dlevel);
	gl.BindFramebuffer(GL_READ_FRAMEBUFFER, rf);
	bind_draw_fbo(df);
	st_scissor(0, 0, 0, 0, 0);
	GLbitfield bits = src->f.depth ?
				  GL_DEPTH_BUFFER_BIT |
					  (src->f.stencil && dst->f.stencil ?
						   GL_STENCIL_BUFFER_BIT :
						   0) :
				  GL_COLOR_BUFFER_BIT;
	if (!src->f.depth)
		gl.ColorMask(1, 1, 1, 1),
			memset(g_st.mask, 0xFF, sizeof g_st.mask);
	gl.BlitFramebuffer(s[0], s[1], s[2], s[3], d[0], d[1], d[2], d[3], bits,
			   linear && !src->f.depth ? GL_LINEAR : GL_NEAREST);
	gl.BindFramebuffer(GL_READ_FRAMEBUFFER, 0);
	g_targets_dirty = 1;
}

static void do_fill(G9Tex *t, uint32_t face, uint32_t level,
		    const int32_t rect[4], uint32_t color)
{
	G9Tex *save_rt[G9_MAX_RT];
	uint8_t save_face[G9_MAX_RT], save_level[G9_MAX_RT];
	G9Tex *save_ds = g_ds;
	memcpy(save_rt, g_rt, sizeof save_rt);
	memcpy(save_face, g_rt_face, sizeof save_face);
	memcpy(save_level, g_rt_level, sizeof save_level);
	G9Tex *one[G9_MAX_RT] = { t };
	uint8_t f[G9_MAX_RT] = { (uint8_t)face },
		l[G9_MAX_RT] = { (uint8_t)level };
	do_set_targets(one, f, l, NULL);
	uint32_t w, h, d;
	level_dims(t, level, &w, &h, &d);
	G9Viewport vp = { 0, 0, w, h, 0, 1 };
	do_clear(rect ? 1 : 0, rect, 1, color, 0, 0, &vp, NULL);
	do_set_targets(save_rt, save_face, save_level, save_ds);
}

static void do_tex_read(G9Tex *t, uint32_t face, uint32_t level, void *dst,
			uint32_t pitch)
{
	tex_make(t);
	if (!t->id)
		return;
	uint32_t w, h, d;
	level_dims(t, level, &w, &h, &d);
	gl.BindFramebuffer(GL_READ_FRAMEBUFFER, fbo_one(t, face, level));
	gl.ReadBuffer(GL_COLOR_ATTACHMENT0);
	gl.PixelStorei(GL_PACK_ALIGNMENT, 1);
	gl.PixelStorei(GL_PACK_ROW_LENGTH, 0);
	uint32_t row = w * t->f.vtexel;
	uint8_t *tmp = scratch((size_t)row * h);
	GLenum fmt = t->f.fmt, type = t->f.type;
	if (g_es && fmt != GL_RGBA)
		fmt = GL_RGBA, type = GL_UNSIGNED_BYTE, row = w * 4,
		tmp = scratch((size_t)row * h);
	gl.ReadPixels(0, 0, (GLsizei)w, (GLsizei)h, fmt, type, tmp);
	if (g_es && t->f.bgra)
		swap_rb(tmp, (size_t)w * h);
	gl.BindFramebuffer(GL_READ_FRAMEBUFFER, 0);
	uint32_t copy = row < pitch ? row : pitch;
	for (uint32_t r = 0; r < h; ++r)
		memcpy((uint8_t *)dst + (size_t)r * pitch,
		       tmp + (size_t)r * row, copy);
}

/* --- buffers and the ring ---------------------------------------------------------- */

static void buf_make(G9Buf *b)
{
	if (b->id)
		return;
	gl.GenBuffers(1, &b->id);
	gl.BindBuffer(GL_COPY_WRITE_BUFFER, b->id);
	gl.BufferData(GL_COPY_WRITE_BUFFER, (GLsizeiptr)b->size, NULL,
		      GL_STATIC_DRAW);
}

static void buf_free_now(void *p)
{
	G9Buf *b = (G9Buf *)((PtrArg *)p)->p;
	if (b->id)
		gl.DeleteBuffers(1, &b->id);
	free(b);
}

typedef struct BufUp {
	G9Buf *b;
	uint32_t off, size;
	uint8_t data[];
} BufUp;

static void buf_upload_now(G9Buf *b, uint32_t off, const void *p, uint32_t n)
{
	buf_make(b);
	gl.BindBuffer(GL_COPY_WRITE_BUFFER, b->id);
	gl.BufferSubData(GL_COPY_WRITE_BUFFER, (GLintptr)off, (GLsizeiptr)n, p);
}

static void buf_upload_op(void *p)
{
	BufUp *u = (BufUp *)p;
	buf_upload_now(u->b, u->off, u->data, u->size);
}

/*
 * The ring: the frame's constants, client vertices and indices. FRAMES
 * segments, each fenced when its frame is presented and waited for before it
 * is written again. Persistently mapped where the driver has buffer storage;
 * else each write maps its own range without synchronising (the fences
 * already do that).
 */
static GLuint g_ring;
static uint8_t *g_ring_map;
static uint32_t g_ring_pos, g_seg;
static GLsync g_seg_fence[FRAMES];
static uint64_t g_t_fence;

#define SEG_SIZE (RING_SIZE / FRAMES)

static uint32_t g_seg_gen =
	1; /* constants copied before this segment are not reused */

static void seg_enter(uint32_t s)
{
	g_seg = s;
	g_seg_gen++;
	g_ring_pos = s * SEG_SIZE;
	if (g_seg_fence[s]) {
		uint64_t t0 = g_prof ? now_ns() : 0;
		gl.ClientWaitSync(g_seg_fence[s], GL_SYNC_FLUSH_COMMANDS_BIT,
				  5000000000ull);
		gl.DeleteSync(g_seg_fence[s]);
		g_seg_fence[s] = NULL;
		if (g_prof)
			g_t_fence += now_ns() - t0;
	}
}

/* copies n bytes into the ring; returns their offset, or UINT32_MAX */
static uint32_t ring_put(const void *data, uint32_t n, uint32_t align)
{
	uint32_t off = (g_ring_pos + align - 1) & ~(align - 1);
	if (off + n > (g_seg + 1) * SEG_SIZE) {
		if (n > SEG_SIZE)
			return UINT32_MAX;
		/* the frame outgrew its segment: on into the next, once the GPU is done with it */
		if (!g_seg_fence[g_seg])
			g_seg_fence[g_seg] =
				gl.FenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
		seg_enter((g_seg + 1) % FRAMES);
		off = g_ring_pos;
	}
	if (g_ring_map)
		memcpy(g_ring_map + off, data, n);
	else {
		gl.BindBuffer(GL_COPY_WRITE_BUFFER, g_ring);
		void *p = gl.MapBufferRange(
			GL_COPY_WRITE_BUFFER, (GLintptr)off, (GLsizeiptr)n,
			GL_MAP_WRITE_BIT | GL_MAP_UNSYNCHRONIZED_BIT |
				GL_MAP_INVALIDATE_RANGE_BIT);
		if (!p)
			return UINT32_MAX;
		memcpy(p, data, n);
		gl.UnmapBuffer(GL_COPY_WRITE_BUFFER);
	}
	g_ring_pos = off + n;
	return off;
}

static void ring_init(void)
{
	gl.GenBuffers(1, &g_ring);
	gl.BindBuffer(GL_COPY_WRITE_BUFFER, g_ring);
	const char *mode = getenv("XIV_GL_RING");
	if (gl.BufferStorage && !(mode && !strcmp(mode, "map"))) {
		GLbitfield f = GL_MAP_WRITE_BIT | GL_MAP_PERSISTENT_BIT |
			       GL_MAP_COHERENT_BIT;
		gl.BufferStorage(GL_COPY_WRITE_BUFFER, RING_SIZE, NULL, f);
		g_ring_map = (uint8_t *)gl.MapBufferRange(GL_COPY_WRITE_BUFFER,
							  0, RING_SIZE, f);
	}
	if (!g_ring_map)
		gl.BufferData(GL_COPY_WRITE_BUFFER, RING_SIZE, NULL,
			      GL_STREAM_DRAW);
	rt_log("[gfx9] ring: %u MB, %s\n", RING_SIZE >> 20,
	       g_ring_map ? "persistently mapped" : "mapped per write");
	seg_enter(0);
}

/* --- shaders and programs ----------------------------------------------------------- */

typedef struct Shd {
	char *src;
	uint64_t hash;
	int pixel;
	GLuint id; /* compiled on first link */
	int failed;
} Shd;

typedef struct Prog {
	GLuint id;
	int state; /* 0 linking, 1 ready, -1 failed */
	Shd *vs, *ps;
	uint64_t key;
} Prog;

static Map g_shds, g_progs;
static SDL_Mutex *g_smlock;
static char g_cache_dir[1024];
static const char *g_dump_dir;
static uint32_t g_n_programs, g_n_binary_hits, g_n_compile_fail;
static uint64_t g_t_compile;

G9Shader *g9_shader_create(const uint32_t *tokens, uint32_t ntokens)
{
	G9Shader *s = (G9Shader *)calloc(1, sizeof *s);
	s->tokens = (uint32_t *)malloc(4ull * ntokens);
	memcpy(s->tokens, tokens, 4ull * ntokens);
	s->ntokens = ntokens;
	SDL_LockMutex(
		g_smlock); /* sm_glsl.c's translations share its buffers */
	int ok = sm_glsl_info(s->tokens, ntokens, &s->info);
	SDL_UnlockMutex(g_smlock);
	if (!ok)
		rt_log("[gfx9] shader %08x: not translatable\n", s->info.hash);
	s->content = fnv64(s->tokens, 4ull * ntokens);
	return s;
}

static void shader_free(void *p)
{
	G9Shader *s = (G9Shader *)((PtrArg *)p)->p;
	free(s->var); /* the translations stay in g_shds: the game makes the same shaders again */
	free(s->tokens);
	free(s);
}

static Shd *shader_variant(G9Shader *s, const SmOpts *o)
{
	uint64_t key = fnv64(o, sizeof *o);
	for (uint32_t i = 0; i < s->nvar; ++i)
		if (s->var[i].key == key)
			return s->var[i].shd;
	uint64_t fk = s->content ^ (key * 0x9E3779B97F4A7C15ull) ^ s->ntokens;
	Shd *sh = (Shd *)map_get(&g_shds, fk);
	if (!sh) {
		sh = (Shd *)calloc(1, sizeof *sh);
		static char src[1 << 20];
		char err[256];
		SmInfo info;
		SDL_LockMutex(g_smlock);
		size_t n = sm_glsl_translate_dialect(
			s->tokens, s->ntokens, o, &info, src, sizeof src, err,
			sizeof err, g_es ? SM_GLSL_ES : SM_GLSL_GL);
		SDL_UnlockMutex(g_smlock);
		if (n) {
			sh->src = (char *)malloc(n + 1);
			memcpy(sh->src, src, n + 1);
			sh->hash = fnv64(src, n);
			sh->pixel = info.pixel;
			if (g_dump_dir && *g_dump_dir) {
				char p[1200];
				snprintf(p, sizeof p, "%s/%016llx.%s",
					 g_dump_dir,
					 (unsigned long long)sh->hash,
					 info.pixel ? "frag" : "vert");
				FILE *f = fopen(p, "w");
				if (f)
					fwrite(src, 1, n, f), fclose(f);
			}
		} else {
			rt_log("[gfx9] shader %08x: %s\n", s->info.hash, err);
			sh->failed = 1;
		}
		map_put(&g_shds, fk, sh);
	}
	if (s->nvar == s->capvar) {
		s->capvar = s->capvar ? s->capvar * 2 : 4;
		s->var = (Variant *)realloc(s->var, s->capvar * sizeof *s->var);
	}
	s->var[s->nvar++] = (Variant){ key, sh };
	return sh;
}

/* the defines the host adds after #version (sm_glsl.h) */
static const char *defines(void)
{
	static char d[128];
	if (!d[0])
		snprintf(d, sizeof d, "%s%s\n",
			 g_clip_dist ? "" : "#define SM_NO_CLIP_DISTANCE\n",
			 g_clip_control ? "" : "#define SM_GL_DEPTH_NEG1\n");
	return d;
}

static void shd_compile(Shd *s)
{
	if (s->id || s->failed)
		return;
	const char *nl = strchr(s->src, '\n');
	const char *parts[3] = { s->src, defines(), nl ? nl + 1 : "" };
	GLint lens[3] = { nl ? (GLint)(nl + 1 - s->src) : (GLint)strlen(s->src),
			  -1, -1 };
	s->id = gl.CreateShader(s->pixel ? GL_FRAGMENT_SHADER :
					   GL_VERTEX_SHADER);
	gl.ShaderSource(s->id, 3, parts, lens);
	gl.CompileShader(s->id);
}

static void log_shader_error(Shd *s)
{
	GLint ok = 0;
	gl.GetShaderiv(s->id, GL_COMPILE_STATUS, &ok);
	if (ok)
		return;
	char log[2048];
	gl.GetShaderInfoLog(s->id, sizeof log, NULL, log);
	rt_log("[gfx9] %s shader %016llx did not compile: %s\n",
	       s->pixel ? "pixel" : "vertex", (unsigned long long)s->hash, log);
	s->failed = 1;
}

static void prog_bind_names(GLuint p)
{
	static const char *const blocks[3] = { "SmVs", "SmPs", "SmAux" };
	for (GLuint i = 0; i < 3; ++i) {
		GLuint bi = gl.GetUniformBlockIndex(p, blocks[i]);
		if (bi != GL_INVALID_INDEX)
			gl.UniformBlockBinding(p, bi, i);
	}
	gl.UseProgram(p);
	g_st.prog = p;
	char name[8];
	for (int s = 0; s < 16; ++s) {
		snprintf(name, sizeof name, "sp%d", s);
		GLint l = gl.GetUniformLocation(p, name);
		if (l >= 0)
			gl.Uniform1i(l, SM_GLSL_TEX_PS(s));
		if (s < 4) {
			snprintf(name, sizeof name, "sv%d", s);
			l = gl.GetUniformLocation(p, name);
			if (l >= 0)
				gl.Uniform1i(l, SM_GLSL_TEX_VS(s));
		}
	}
}

static void bin_path(char *p, size_t n, uint64_t key)
{
	snprintf(p, n, "%s/%016llx.bin", g_cache_dir, (unsigned long long)key);
}

static int prog_from_disk(Prog *pr)
{
	if (!g_cache_dir[0])
		return 0;
	char path[1200];
	bin_path(path, sizeof path, pr->key);
	FILE *f = fopen(path, "rb");
	if (!f)
		return 0;
	fseek(f, 0, SEEK_END);
	long n = ftell(f);
	fseek(f, 0, SEEK_SET);
	int ok = 0;
	if (n > 8) {
		uint8_t *b = (uint8_t *)malloc((size_t)n);
		if (fread(b, 1, (size_t)n, f) == (size_t)n) {
			GLenum fmt;
			memcpy(&fmt, b, 4);
			pr->id = gl.CreateProgram();
			gl.ProgramBinary(pr->id, fmt, b + 8, (GLsizei)(n - 8));
			GLint st = 0;
			gl.GetProgramiv(pr->id, GL_LINK_STATUS, &st);
			if (st)
				ok = 1;
			else
				gl.DeleteProgram(pr->id), pr->id = 0;
		}
		free(b);
	}
	fclose(f);
	return ok;
}

static void prog_to_disk(Prog *pr)
{
	if (!g_cache_dir[0])
		return;
	GLint n = 0;
	gl.GetProgramiv(pr->id, GL_PROGRAM_BINARY_LENGTH, &n);
	if (n <= 0)
		return;
	uint8_t *b = (uint8_t *)malloc((size_t)n + 8);
	GLenum fmt = 0;
	GLsizei got = 0;
	gl.GetProgramBinary(pr->id, n, &got, &fmt, b + 8);
	memcpy(b, &fmt, 4);
	memset(b + 4, 0, 4);
	char path[1200], tmp[1210];
	bin_path(path, sizeof path, pr->key);
	snprintf(tmp, sizeof tmp, "%s.tmp", path);
	FILE *f = fopen(tmp, "wb");
	if (f) {
		fwrite(b, 1, (size_t)got + 8, f);
		fclose(f);
		rename(tmp, path);
	}
	free(b);
}

/* finishes a link; 1 ready, 0 still linking (parallel compiles), -1 failed */
static int prog_check(Prog *pr, int wait)
{
	if (pr->state)
		return pr->state;
	if (!wait && g_parallel) {
		GLint done = 0;
		gl.GetProgramiv(pr->id, GL_COMPLETION_STATUS_KHR, &done);
		if (!done)
			return 0;
	}
	GLint ok = 0;
	gl.GetProgramiv(pr->id, GL_LINK_STATUS, &ok);
	if (!ok) {
		log_shader_error(pr->vs);
		log_shader_error(pr->ps);
		char log[2048];
		gl.GetProgramInfoLog(pr->id, sizeof log, NULL, log);
		rt_log("[gfx9] program %016llx did not link: %s\n",
		       (unsigned long long)pr->key, log);
		g_n_compile_fail++;
		pr->state = -1;
		return -1;
	}
	prog_bind_names(pr->id);
	prog_to_disk(pr);
	pr->state = 1;
	return 1;
}

static Prog *program(Shd *vs, Shd *ps)
{
	uint64_t key = vs->hash * 31 + ps->hash + (g_es ? 7 : 0) +
		       (g_clip_control ? 0 : 3) + (g_clip_dist ? 0 : 5);
	Prog *pr = (Prog *)map_get(&g_progs, key);
	if (pr)
		return pr;
	pr = (Prog *)calloc(1, sizeof *pr);
	pr->vs = vs, pr->ps = ps, pr->key = key;
	map_put(&g_progs, key, pr);
	if (vs->failed || ps->failed) {
		pr->state = -1;
		return pr;
	}
	uint64_t t0 = g_prof ? now_ns() : 0;
	g_n_programs++;
	if (prog_from_disk(pr)) {
		g_n_binary_hits++;
		prog_bind_names(pr->id);
		pr->state = 1;
	} else {
		shd_compile(vs);
		shd_compile(ps);
		pr->id = gl.CreateProgram();
		gl.AttachShader(pr->id, vs->id);
		gl.AttachShader(pr->id, ps->id);
		gl.ProgramParameteri(pr->id, GL_PROGRAM_BINARY_RETRIEVABLE_HINT,
				     GL_TRUE);
		gl.LinkProgram(pr->id);
	}
	if (g_prof)
		g_t_compile += now_ns() - t0;
	if (g_n_programs % 200 == 0)
		rt_log("[gfx9] %u programs (%u from the disk cache, %u failed)\n",
		       g_n_programs, g_n_binary_hits, g_n_compile_fail);
	return pr;
}

/* --- samplers -------------------------------------------------------------------- */

static Map g_samplers;

static GLenum address(uint32_t a)
{
	switch (a) {
	case 2:
		return GL_MIRRORED_REPEAT;
	case 3:
		return GL_CLAMP_TO_EDGE;
	case 4:
		return g_border ? GL_CLAMP_TO_BORDER : GL_CLAMP_TO_EDGE;
	case 5:
		return g_mirror_once ? GL_MIRROR_CLAMP_TO_EDGE :
				       GL_CLAMP_TO_EDGE;
	default:
		return GL_REPEAT;
	}
}

static GLuint sampler(const G9Sampler *s, int compare, int srgb)
{
	struct {
		G9Sampler s;
		int cmp, srgb;
	} k;
	memset(&k, 0, sizeof k);
	k.s = *s;
	k.s.srgb = 0;
	k.s.lod_bias = 0; /* the shader adds it (SmAux.lod_bias) */
	k.cmp = compare;
	k.srgb = srgb;
	uint64_t h = fnv64(&k, sizeof k);
	GLuint r = (GLuint)(uintptr_t)map_get(&g_samplers, h);
	if (r)
		return r;
	gl.GenSamplers(1, &r);
	gl.SamplerParameteri(r, GL_TEXTURE_WRAP_S, (GLint)address(s->addr_u));
	gl.SamplerParameteri(r, GL_TEXTURE_WRAP_T, (GLint)address(s->addr_v));
	gl.SamplerParameteri(r, GL_TEXTURE_WRAP_R, (GLint)address(s->addr_w));
	int lin_mag = s->mag >= 2, lin_min = s->min >= 2;
	gl.SamplerParameteri(r, GL_TEXTURE_MAG_FILTER,
			     lin_mag ? GL_LINEAR : GL_NEAREST);
	GLenum minf;
	if (s->mip == 0)
		minf = lin_min ? GL_LINEAR : GL_NEAREST;
	else if (s->mip >= 2)
		minf = lin_min ? GL_LINEAR_MIPMAP_LINEAR :
				 GL_NEAREST_MIPMAP_LINEAR;
	else
		minf = lin_min ? GL_LINEAR_MIPMAP_NEAREST :
				 GL_NEAREST_MIPMAP_NEAREST;
	gl.SamplerParameteri(r, GL_TEXTURE_MIN_FILTER, (GLint)minf);
	if (s->mip)
		gl.SamplerParameterf(r, GL_TEXTURE_MIN_LOD,
				     (float)s->max_level);
	if ((s->min == 3 || s->mag == 3) && g_aniso && s->max_aniso > 1) {
		float m = s->max_aniso > 16 ? 16.0f : s->max_aniso;
		gl.SamplerParameterf(r, GL_TEXTURE_MAX_ANISOTROPY,
				     m < g_max_aniso ? m : g_max_aniso);
	}
	if (g_border) {
		uint32_t bc = s->border;
		float c[4] = { ((bc >> 16) & 255) / 255.0f,
			       ((bc >> 8) & 255) / 255.0f, (bc & 255) / 255.0f,
			       (bc >> 24) / 255.0f };
		gl.SamplerParameterfv(r, GL_TEXTURE_BORDER_COLOR, c);
	}
	if (compare) {
		gl.SamplerParameteri(r, GL_TEXTURE_COMPARE_MODE,
				     GL_COMPARE_REF_TO_TEXTURE);
		gl.SamplerParameteri(r, GL_TEXTURE_COMPARE_FUNC, GL_LEQUAL);
	}
	if (g_srgb_decode)
		gl.SamplerParameteri(r, GL_TEXTURE_SRGB_DECODE_EXT,
				     srgb ? GL_DECODE_EXT : GL_SKIP_DECODE_EXT);
	map_put(&g_samplers, h, (void *)(uintptr_t)r);
	return r;
}

/* --- draws ----------------------------------------------------------------------- */

static G9Tex *g_dummy[3];
static GLuint g_vao;
static struct {
	int on, integer;
	GLuint buf;
	uintptr_t ptr;
	GLint size;
	GLenum type;
	GLboolean norm;
	GLsizei stride;
	GLuint divisor;
} g_attr[16];
static GLuint g_bound_array = (GLuint)-1, g_bound_elems = (GLuint)-1;
static uint64_t g_n_draws, g_n_skipped;

typedef struct VFmt {
	GLint size;
	GLenum type;
	GLboolean norm;
	uint8_t integer; /* SmOpts.attr_int */
} VFmt;

static int vertex_format(uint32_t type, VFmt *f)
{
	static const VFmt t[17] = {
		{ 1, GL_FLOAT, 0, 0 },
		{ 2, GL_FLOAT, 0, 0 },
		{ 3, GL_FLOAT, 0, 0 },
		{ 4, GL_FLOAT, 0, 0 },
		{ GL_BGRA, GL_UNSIGNED_BYTE, 1, 0 }, /* D3DCOLOR */
		{ 4, GL_UNSIGNED_BYTE, 0, 2 },
		{ 2, GL_SHORT, 0, 1 },
		{ 4, GL_SHORT, 0, 1 },
		{ 4, GL_UNSIGNED_BYTE, 1, 0 },
		{ 2, GL_SHORT, 1, 0 },
		{ 4, GL_SHORT, 1, 0 },
		{ 2, GL_UNSIGNED_SHORT, 1, 0 },
		{ 4, GL_UNSIGNED_SHORT, 1, 0 },
		{ 1, GL_UNSIGNED_INT, 0,
		  3 }, /* UDEC3, DEC3N: unpacked by the shader */
		{ 1, GL_UNSIGNED_INT, 0, 4 },
		{ 2, GL_HALF_FLOAT, 0, 0 },
		{ 4, GL_HALF_FLOAT, 0, 0 },
	};
	if (type > 16)
		return 0;
	*f = t[type];
	if (type == 4 && !g_bgra_vertex)
		f->size = 4, f->integer = SM_ATTR_BGRA;
	return 1;
}

static void bind_array(GLuint b)
{
	if (g_bound_array != b)
		gl.BindBuffer(GL_ARRAY_BUFFER, b), g_bound_array = b;
}

static void set_attr(GLuint r, GLuint buf, uintptr_t ptr, const VFmt *f,
		     GLsizei stride, GLuint divisor)
{
	if (!g_attr[r].on)
		gl.EnableVertexAttribArray(r), g_attr[r].on = 1;
	int integer = f->integer && f->integer != SM_ATTR_BGRA;
	if (g_attr[r].buf != buf || g_attr[r].ptr != ptr ||
	    g_attr[r].size != f->size || g_attr[r].type != f->type ||
	    g_attr[r].norm != f->norm || g_attr[r].stride != stride ||
	    g_attr[r].integer != integer) {
		bind_array(buf);
		if (integer)
			gl.VertexAttribIPointer(r, f->size, f->type, stride,
						(const void *)ptr);
		else
			gl.VertexAttribPointer(r, f->size, f->type, f->norm,
					       stride, (const void *)ptr);
		g_attr[r].buf = buf, g_attr[r].ptr = ptr,
		g_attr[r].size = f->size, g_attr[r].type = f->type,
		g_attr[r].norm = f->norm, g_attr[r].stride = stride,
		g_attr[r].integer = integer;
	}
	if (g_attr[r].divisor != divisor)
		gl.VertexAttribDivisor(r, divisor), g_attr[r].divisor = divisor;
}

static void unset_attr(GLuint r)
{
	if (g_attr[r].on)
		gl.DisableVertexAttribArray(r), g_attr[r].on = 0;
	gl.VertexAttrib4f(r, 0, 0, 0, 1);
}

static GLenum blend_factor(uint32_t f, int alpha)
{
	switch (f) {
	case 1:
		return GL_ZERO;
	case 2:
		return GL_ONE;
	case 3:
		return GL_SRC_COLOR;
	case 4:
		return GL_ONE_MINUS_SRC_COLOR;
	case 5:
		return GL_SRC_ALPHA;
	case 6:
		return GL_ONE_MINUS_SRC_ALPHA;
	case 7:
		return GL_DST_ALPHA;
	case 8:
		return GL_ONE_MINUS_DST_ALPHA;
	case 9:
		return GL_DST_COLOR;
	case 10:
		return GL_ONE_MINUS_DST_COLOR;
	case 11:
		return alpha ? GL_ONE : GL_SRC_ALPHA_SATURATE;
	case 14:
		return GL_CONSTANT_COLOR;
	case 15:
		return GL_ONE_MINUS_CONSTANT_COLOR;
	default:
		return GL_ONE;
	}
}

static GLenum blend_op(uint32_t op)
{
	switch (op) {
	case 2:
		return GL_FUNC_SUBTRACT;
	case 3:
		return GL_FUNC_REVERSE_SUBTRACT;
	case 4:
		return GL_MIN;
	case 5:
		return GL_MAX;
	default:
		return GL_FUNC_ADD;
	}
}

static GLenum compare(uint32_t f)
{
	static const GLenum m[9] = { GL_ALWAYS,	  GL_NEVER,  GL_LESS,
				     GL_EQUAL,	  GL_LEQUAL, GL_GREATER,
				     GL_NOTEQUAL, GL_GEQUAL, GL_ALWAYS };
	return f < 9 ? m[f] : GL_ALWAYS;
}

static GLenum stencil_op(uint32_t op)
{
	static const GLenum m[9] = { GL_KEEP,	 GL_KEEP,      GL_ZERO,
				     GL_REPLACE, GL_INCR,      GL_DECR,
				     GL_INVERT,	 GL_INCR_WRAP, GL_DECR_WRAP };
	return op < 9 ? m[op] : GL_KEEP;
}

static GLenum draw_prim(uint32_t prim, uint32_t count, uint32_t *n)
{
	switch (prim) {
	case 1:
		*n = count;
		return GL_POINTS;
	case 2:
		*n = count * 2;
		return GL_LINES;
	case 3:
		*n = count + 1;
		return GL_LINE_STRIP;
	case 5:
		*n = count + 2;
		return GL_TRIANGLE_STRIP;
	case 6:
		*n = count + 2;
		return GL_TRIANGLE_FAN;
	default:
		*n = count * 3;
		return GL_TRIANGLES;
	}
}

static void set_ubo(int i, uint32_t off, uint32_t size)
{
	if (g_st.valid && g_st.ubo[i] == g_ring && g_st.ubo_off[i] == off)
		return;
	gl.BindBufferRange(GL_UNIFORM_BUFFER, (GLuint)i, g_ring, (GLintptr)off,
			   (GLsizeiptr)size);
	g_st.ubo[i] = g_ring, g_st.ubo_off[i] = off;
}

/* the constants of the last draw, so an unchanged set is not copied again */
static struct {
	uint8_t vs[sizeof(SmGlslVsConsts)], ps[sizeof(SmGlslPsConsts)],
		aux[sizeof(SmAux)];
	uint32_t off[3], seg_gen[3];
} g_last;

static uint32_t const_put(int i, uint8_t *last, const void *const *parts,
			  const uint32_t *sizes, int n, uint32_t total)
{
	uint8_t buf[sizeof(SmGlslVsConsts)];
	uint32_t o = 0;
	for (int k = 0; k < n; ++k)
		memcpy(buf + o, parts[k], sizes[k]), o += sizes[k];
	if (g_last.seg_gen[i] == g_seg_gen && !memcmp(buf, last, total))
		return g_last.off[i];
	uint32_t off = ring_put(buf, total, (uint32_t)g_ubo_align);
	if (off == UINT32_MAX)
		return off;
	memcpy(last, buf, total);
	g_last.off[i] = off;
	g_last.seg_gen[i] = g_seg_gen;
	return off;
}

static void bind_tex(int unit, G9Tex *t, GLuint samp)
{
	if (g_unit[unit].id != t->id || g_unit[unit].target != t->target) {
		active_unit(unit);
		gl.BindTexture(t->target, t->id);
		g_unit[unit].id = t->id, g_unit[unit].target = t->target;
	}
	if (g_unit[unit].samp != samp)
		gl.BindSampler((GLuint)unit, samp), g_unit[unit].samp = samp;
}

static void do_draw(const G9Draw *d)
{
	if (!bind_targets())
		return;

	/* the shader variants this draw needs (as gfx9_vulkan.c) */
	SmOpts vo, po;
	memset(&vo, 0, sizeof vo);
	memset(&po, 0, sizeof po);
	const SmInfo *vi = &d->vs->info, *pi = &d->ps->info;
	const G9Elem *el_of[16] = { 0 };
	VFmt vf[16];
	for (uint32_t i = 0; i < vi->nin; ++i) {
		const SmDecl *in = &vi->in[i];
		uint32_t reg = in->reg & 15;
		const G9Elem *e = NULL;
		for (uint32_t j = 0; j < d->nel && !e; ++j)
			if (d->el[j].usage == in->usage &&
			    d->el[j].index == in->index)
				e = &d->el[j];
		if (!e && in->usage == SM_POSITION)
			for (uint32_t j = 0; j < d->nel; ++j)
				if (d->el[j].usage == SM_POSITIONT &&
				    d->el[j].index == in->index)
					e = &d->el[j];
		if (e && e->stream < G9_MAX_STREAMS &&
		    d->stream[e->stream].stride &&
		    vertex_format(e->type, &vf[reg])) {
			vo.attr_int[reg] = vf[reg].integer;
			el_of[reg] = e;
		}
	}
	for (uint32_t i = 0; i < pi->nin; ++i) {
		int found = 0;
		for (uint32_t j = 0; j < vi->nout; ++j)
			found |= vi->out[j].usage == pi->in[i].usage &&
				 vi->out[j].index == pi->in[i].index;
		if (!found && vo.nvs_extra < 16)
			vo.vs_extra[vo.nvs_extra++] = pi->in[i];
	}
	po.alpha_func = d->rs.alpha_func;
	po.no_depth_out = pi->writes_depth && !g_ds;
	for (uint32_t s = 0; s < G9_PS_SAMPLERS; ++s)
		if (d->tex[s] && d->tex[s]->f.depth && pi->sampler[s] == 2) {
			if (d->tex[s]->f.depth_read)
				po.depth_mask |= (uint16_t)(1u << s);
			else
				po.shadow_mask |= (uint16_t)(1u << s);
		}
	Shd *vs = shader_variant(d->vs, &vo), *ps = shader_variant(d->ps, &po);
	if (vs->failed || ps->failed)
		return;
	Prog *pr = program(vs, ps);
	int scene = d->rs.zenable &&
		    g_ds; /* the 3D scene may wait for its compile */
	if (prog_check(pr, !scene) <= 0) {
		g_n_skipped++;
		return;
	}
	if (g_st.prog != pr->id || !g_st.valid)
		gl.UseProgram(pr->id), g_st.prog = pr->id;

	/* constants */
	float vw = (float)d->vp.w, vh = (float)d->vp.h;
	SmAux aux;
	memset(&aux, 0, sizeof aux);
	aux.half_pixel[0] = 1.0f / (vw >= 1.0f ? vw : 1.0f);
	aux.half_pixel[1] = -1.0f / (vh >= 1.0f ? vh : 1.0f);
	aux.alpha_ref[0] = (d->rs.alpha_ref & 255) / 255.0f;
	for (uint32_t s = 0; s < G9_PS_SAMPLERS; ++s)
		aux.lod_bias[s] = d->samp[s].lod_bias;
	memcpy(aux.clip, d->clip, sizeof aux.clip);
	aux.clip_on[0] = d->clip_on;
	aux.rscale[0] = aux.rscale[1] = 1.0f;
	const void *vparts[3] = { d->vsc, d->vsi, d->vsb };
	const uint32_t vsizes[3] = { G9_VS_FLOATS * 16, 16 * 16, 16 * 4 };
	const void *pparts[3] = { d->psc, d->psi, d->psb };
	const uint32_t psizes[3] = { G9_PS_FLOATS * 16, 16 * 16, 16 * 4 };
	const void *aparts[1] = { &aux };
	const uint32_t asizes[1] = { (uint32_t)sizeof aux };
	uint32_t o0 = const_put(0, g_last.vs, vparts, vsizes, 3,
				sizeof(SmGlslVsConsts));
	uint32_t o1 = const_put(1, g_last.ps, pparts, psizes, 3,
				sizeof(SmGlslPsConsts));
	uint32_t o2 = const_put(2, g_last.aux, aparts, asizes, 1, sizeof aux);
	if (o0 == UINT32_MAX || o1 == UINT32_MAX || o2 == UINT32_MAX)
		return;
	set_ubo(0, o0, sizeof(SmGlslVsConsts));
	set_ubo(1, o1, sizeof(SmGlslPsConsts));
	set_ubo(2, o2, sizeof aux);

	/* vertices: streams the game keeps on the GPU, or the draw's bytes through the ring */
	uint32_t n;
	GLenum prim = draw_prim(d->prim, d->count, &n);
	int32_t base = d->index_size ? d->base_vertex : 0;
	int emulate_base = base && !gl.DrawElementsBaseVertex;
	GLuint sbuf[G9_MAX_STREAMS];
	uintptr_t soff[G9_MAX_STREAMS];
	uint32_t done = 0;
	for (uint32_t r = 0; r < 16; ++r) {
		const G9Elem *e = el_of[r];
		if (!e)
			continue;
		uint32_t s = e->stream;
		const G9Stream *st = &d->stream[s];
		if (!(done & (1u << s))) {
			if (st->buf) {
				buf_make(st->buf);
				sbuf[s] = st->buf->id, soff[s] = st->offset;
			} else if (st->data) {
				uint32_t off = ring_put(st->data, st->size, 16);
				if (off == UINT32_MAX)
					return;
				sbuf[s] = g_ring, soff[s] = off;
			} else
				return;
			done |= 1u << s;
		}
		int inst = (st->freq & 0x80000000u) != 0;
		intptr_t p = (intptr_t)soff[s] + e->offset;
		if (emulate_base && !inst)
			p += (intptr_t)base * st->stride;
		if (p < 0) {
			static int told;
			if (!told++)
				rt_log("[gfx9] a draw before its stream's start (base vertex %d): skipped\n",
				       base);
			return;
		}
		set_attr(r, sbuf[s], (uintptr_t)p, &vf[r], (GLsizei)st->stride,
			 inst ? 1 : 0);
	}
	/* an input nothing feeds reads (0, 0, 0, 1), as on D3D9 */
	for (uint32_t i = 0; i < vi->nin; ++i)
		if (!el_of[vi->in[i].reg & 15])
			unset_attr(vi->in[i].reg & 15);
	for (uint32_t r = 0; r < 16; ++r)
		if (!el_of[r] && g_attr[r].on)
			gl.DisableVertexAttribArray(r), g_attr[r].on = 0;

	GLenum itype = 0;
	uintptr_t ioff = 0;
	if (d->index_size) {
		uint32_t isz = d->index_size;
		itype = isz == 2 ? GL_UNSIGNED_SHORT : GL_UNSIGNED_INT;
		GLuint ib;
		if (d->ibuf && !(d->ibuf_offset % isz)) {
			buf_make(d->ibuf);
			ib = d->ibuf->id;
			ioff = d->ibuf_offset + (uintptr_t)d->first * isz;
		} else {
			if (!d->idata)
				return;
			uint32_t off = ring_put((const uint8_t *)d->idata +
							(size_t)d->first * isz,
						n * isz, 16);
			if (off == UINT32_MAX)
				return;
			ib = g_ring, ioff = off;
		}
		if (g_bound_elems != ib)
			gl.BindBuffer(GL_ELEMENT_ARRAY_BUFFER, ib),
				g_bound_elems = ib;
	}

	/* textures */
	for (uint32_t b = 0; b < G9_SAMPLERS; ++b) {
		int isvs = b >= G9_PS_SAMPLERS;
		uint32_t s = isvs ? b - G9_PS_SAMPLERS : b;
		uint8_t type =
			isvs ? (s < G9_VS_SAMPLERS ? vi->sampler[s] : 0) :
			       pi->sampler[s];
		if (!type)
			continue;
		G9Tex *t = d->tex[b];
		int want = type == 3 ? G9_TEX_CUBE :
			   type == 4 ? G9_TEX_3D :
				       G9_TEX_2D;
		int shadow = !isvs && ((po.shadow_mask >> s) & 1),
		    depth = !isvs && ((po.depth_mask >> s) & 1);
		if (t)
			tex_make(t);
		if (!t || t->type != want || !t->id ||
		    (t->f.depth && !shadow && !depth))
			t = g_dummy[want == G9_TEX_CUBE ? 1 :
				    want == G9_TEX_3D	? 2 :
							  0];
		int srgb = !isvs && d->samp[b].srgb && t->srgb;
		if (!isvs && d->samp[b].srgb && !t->srgb) {
			static int told;
			if (!told++)
				rt_log("[gfx9] an sRGB read of a texture made without an sRGB format: read as linear\n");
		}
		bind_tex(isvs ? SM_GLSL_TEX_VS((int)s) : (int)s, t,
			 sampler(&d->samp[b], shadow, srgb));
	}

	/* fixed-function state */
	GLint vp[4] = { (GLint)d->vp.x, (GLint)d->vp.y, (GLint)d->vp.w,
			(GLint)d->vp.h };
	if (!g_st.valid || memcmp(vp, g_st.vp, sizeof vp))
		gl.Viewport(vp[0], vp[1], vp[2], vp[3]),
			memcpy(g_st.vp, vp, sizeof vp);
	if (!g_st.valid || g_st.zr[0] != d->vp.minz || g_st.zr[1] != d->vp.maxz)
		gl.DepthRangef(d->vp.minz, d->vp.maxz), g_st.zr[0] = d->vp.minz,
							g_st.zr[1] = d->vp.maxz;
	if (d->rs.scissor) {
		int32_t l = d->scissor[0] > 0 ? d->scissor[0] : 0,
			t = d->scissor[1] > 0 ? d->scissor[1] : 0;
		int32_t r = d->scissor[2] < (int32_t)g_fb_w ? d->scissor[2] :
							      (int32_t)g_fb_w;
		int32_t b = d->scissor[3] < (int32_t)g_fb_h ? d->scissor[3] :
							      (int32_t)g_fb_h;
		if (r <= l || b <= t)
			return;
		st_scissor(1, l, t, r - l, b - t);
	} else
		st_scissor(0, 0, 0, 0, 0);
	/* write masks: D3DCOLORWRITEENABLE R 1, G 2, B 4, A 8 */
	for (int i = 0; i < G9_MAX_RT; ++i) {
		uint8_t m = d->rs.write_mask[i] & 15;
		if (g_st.valid && g_st.mask[i] == m)
			continue;
		if (gl.ColorMaski)
			gl.ColorMaski((GLuint)i, m & 1, (m >> 1) & 1,
				      (m >> 2) & 1, (m >> 3) & 1);
		else if (i == 0)
			gl.ColorMask(m & 1, (m >> 1) & 1, (m >> 2) & 1,
				     (m >> 3) & 1);
		g_st.mask[i] = m;
	}
	int blend = d->rs.blend != 0;
	st_enable(GL_BLEND, blend, &g_st.blend);
	if (blend) {
		uint32_t s = d->rs.src, dd = d->rs.dst;
		uint32_t sa = d->rs.sep_alpha ? d->rs.src_a : s,
			 da = d->rs.sep_alpha ? d->rs.dst_a : dd;
		GLenum bs = blend_factor(s, 0), bd = blend_factor(dd, 0),
		       bsa = blend_factor(sa, 1), bda = blend_factor(da, 1);
		if (s == 12) /* BOTHSRCALPHA */
			bs = bsa = GL_SRC_ALPHA,
			bd = bda = GL_ONE_MINUS_SRC_ALPHA;
		else if (s == 13) /* BOTHINVSRCALPHA */
			bs = bsa = GL_ONE_MINUS_SRC_ALPHA,
			bd = bda = GL_SRC_ALPHA;
		GLenum op = blend_op(d->rs.op),
		       opa = blend_op(d->rs.sep_alpha ? d->rs.op_a : d->rs.op);
		if (!g_st.valid || bs != g_st.bsrc || bd != g_st.bdst ||
		    bsa != g_st.bsrc_a || bda != g_st.bdst_a)
			gl.BlendFuncSeparate(bs, bd, bsa, bda),
				g_st.bsrc = bs, g_st.bdst = bd,
				g_st.bsrc_a = bsa, g_st.bdst_a = bda;
		if (!g_st.valid || op != g_st.bop || opa != g_st.bop_a)
			gl.BlendEquationSeparate(op, opa), g_st.bop = op,
							   g_st.bop_a = opa;
		uint32_t bf = d->rs.blend_factor;
		if (!g_st.valid || bf != g_st.bcolor)
			gl.BlendColor(((bf >> 16) & 255) / 255.0f,
				      ((bf >> 8) & 255) / 255.0f,
				      (bf & 255) / 255.0f, (bf >> 24) / 255.0f),
				g_st.bcolor = bf;
	}
	int z = g_ds && d->rs.zenable;
	st_enable(GL_DEPTH_TEST, z, &g_st.ztest);
	if (z) {
		GLenum zf = compare(d->rs.zfunc);
		if (!g_st.valid || zf != g_st.zfunc)
			gl.DepthFunc(zf), g_st.zfunc = zf;
	}
	int zw = z && d->rs.zwrite;
	if (!g_st.valid || zw != g_st.zwrite)
		gl.DepthMask((GLboolean)zw), g_st.zwrite = zw;
	int st = g_ds && g_ds->f.stencil && d->rs.stencil;
	st_enable(GL_STENCIL_TEST, st, &g_st.stest);
	if (st) {
		/* D3D9's front face is clockwise (GL_CCW here); the CCW operations are the back's */
		GLenum ff = compare(d->rs.sfunc),
		       bf = d->rs.two_sided ? compare(d->rs.ccw_sfunc) : ff;
		GLint ref = (GLint)(d->rs.stencil_ref & 0xFF);
		GLuint rm = d->rs.sread;
		if (!g_st.valid || ff != g_st.sfunc[0] || bf != g_st.sfunc[1] ||
		    ref != g_st.sref || rm != g_st.sread) {
			gl.StencilFuncSeparate(GL_FRONT, ff, ref, rm);
			gl.StencilFuncSeparate(GL_BACK, bf, ref, rm);
			g_st.sfunc[0] = ff, g_st.sfunc[1] = bf, g_st.sref = ref,
			g_st.sread = rm;
		}
		GLenum fo[3] = { stencil_op(d->rs.sfail),
				 stencil_op(d->rs.szfail),
				 stencil_op(d->rs.spass) };
		GLenum bo[3] = { fo[0], fo[1], fo[2] };
		if (d->rs.two_sided)
			bo[0] = stencil_op(d->rs.ccw_sfail),
			bo[1] = stencil_op(d->rs.ccw_szfail),
			bo[2] = stencil_op(d->rs.ccw_spass);
		if (!g_st.valid || memcmp(fo, g_st.sop[0], sizeof fo) ||
		    memcmp(bo, g_st.sop[1], sizeof bo)) {
			gl.StencilOpSeparate(GL_FRONT, fo[0], fo[1], fo[2]);
			gl.StencilOpSeparate(GL_BACK, bo[0], bo[1], bo[2]);
			memcpy(g_st.sop[0], fo, sizeof fo);
			memcpy(g_st.sop[1], bo, sizeof bo);
		}
	}
	GLuint sw = st ? d->rs.swrite : 0xFF;
	if (!g_st.valid || sw != g_st.swrite)
		gl.StencilMask(sw), g_st.swrite = sw;
	/* D3DCULL: NONE 1, CW 2 (cull clockwise, D3D9's front), CCW 3 */
	int cull = d->rs.cull == 2 || d->rs.cull == 3;
	st_enable(GL_CULL_FACE, cull, &g_st.cull);
	if (cull) {
		GLenum cf = d->rs.cull == 2 ? GL_FRONT : GL_BACK;
		if (!g_st.valid || cf != g_st.cull_face)
			gl.CullFace(cf), g_st.cull_face = cf;
	}
	float bias[2] = { d->rs.depth_bias * 16777215.0f, d->rs.slope_bias };
	int off = bias[0] != 0 || bias[1] != 0;
	st_enable(GL_POLYGON_OFFSET_FILL, off, &g_st.poly_off);
	if (off && (!g_st.valid || memcmp(bias, g_st.bias, sizeof bias)))
		gl.PolygonOffset(bias[1], bias[0]),
			memcpy(g_st.bias, bias, sizeof bias);
	if (gl.PolygonMode) {
		int line = d->rs.fill == 2;
		if (!g_st.valid || line != g_st.fill_line)
			gl.PolygonMode(GL_FRONT_AND_BACK,
				       line ? GL_LINE : GL_FILL),
				g_st.fill_line = line;
	}
	g_st.valid = 1;

	/* the draw */
	GLsizei inst = d->instances > 1 ? (GLsizei)d->instances : 1;
	if (d->index_size) {
		const void *ip = (const void *)ioff;
		if (base && !emulate_base) {
			if (inst > 1)
				gl.DrawElementsInstancedBaseVertex(prim,
								   (GLsizei)n,
								   itype, ip,
								   inst, base);
			else
				gl.DrawElementsBaseVertex(prim, (GLsizei)n,
							  itype, ip, base);
		} else if (inst > 1)
			gl.DrawElementsInstanced(prim, (GLsizei)n, itype, ip,
						 inst);
		else
			gl.DrawElements(prim, (GLsizei)n, itype, ip);
	} else if (inst > 1)
		gl.DrawArraysInstanced(prim, (GLint)d->first, (GLsizei)n, inst);
	else
		gl.DrawArrays(prim, (GLint)d->first, (GLsizei)n);
	g_n_draws++;
}

/* --- present ------------------------------------------------------------------------- */

static GLuint g_tq[FRAMES]; /* GPU time per frame (XIV_GL_PROF) */
static int g_tq_used[FRAMES];
static uint32_t g_frame;

static void prof_frame(void)
{
	static uint64_t t_last, frames, t_cpu_max, gpu_ns, gpu_n;
	static uint64_t draws0, skipped0;
	uint64_t t = now_ns();
	if (t_last && t - t_last > t_cpu_max)
		t_cpu_max = t - t_last;
	if (gl.GetQueryObjectui64v) {
		uint32_t q = g_frame % FRAMES;
		if (g_tq_used[q]) {
			GLuint64 ns = 0;
			gl.GetQueryObjectui64v(g_tq[q], GL_QUERY_RESULT, &ns);
			gpu_ns += ns, gpu_n++;
		}
	}
	static uint64_t t0;
	if (!t0)
		t0 = t;
	if (++frames % 600 == 0) {
		double secs = (t - t0) / 1e9;
		rt_log("[gfx9] %.1f fps (slowest frame %.1f ms); per frame: %.0f draws, %.1f skipped while compiling, "
		       "GPU %.2f ms, fence waits %.2f ms, compiles %.2f ms, game thread waits %.2f ms at present, %.2f ms in %.1f reads\n",
		       600 / secs, t_cpu_max / 1e6,
		       (g_n_draws - draws0) / 600.0,
		       (g_n_skipped - skipped0) / 600.0,
		       gpu_n ? gpu_ns / 1e6 / gpu_n : 0.0, g_t_fence / 6e8,
		       g_t_compile / 6e8, g_t_wait / 6e8, g_t_sync / 6e8,
		       g_n_sync / 600.0);
		g_t_sync = g_n_sync = 0;
		t0 = t, t_cpu_max = 0, gpu_ns = gpu_n = 0, g_t_fence = 0,
		g_t_compile = 0, g_t_wait = 0;
		draws0 = g_n_draws, skipped0 = g_n_skipped;
	}
	t_last = t;
}

static void do_present(G9Tex *bb)
{
	static int query_open;
	if (query_open)
		gl.EndQuery(GL_TIME_ELAPSED), query_open = 0;
	int w = 0, h = 0;
	SDL_GetWindowSizeInPixels(g_win, &w, &h);
	bind_draw_fbo(0);
	st_scissor(0, 0, 0, 0, 0);
	gl.Viewport(0, 0, w, h);
	g_st.vp[2] = -1;
	gl.ColorMask(1, 1, 1, 1);
	memset(g_st.mask, 0xFF, sizeof g_st.mask);
	gl.ClearColor(0, 0, 0, 1);
	gl.Clear(GL_COLOR_BUFFER_BIT);
	if (bb && w > 0 && h > 0) {
		tex_make(bb);
		if (bb->id) {
			/* the back buffer scaled into the window, aspect kept; flipped, since GL's rows go up */
			float s = fminf((float)w / bb->w, (float)h / bb->h);
			int qw = (int)(bb->w * s), qh = (int)(bb->h * s);
			int x0 = (w - qw) / 2, y0 = (h - qh) / 2;
			gl.BindFramebuffer(GL_READ_FRAMEBUFFER,
					   fbo_one(bb, 0, 0));
			bind_draw_fbo(0);
			gl.BlitFramebuffer(0, 0, (GLint)bb->w, (GLint)bb->h, x0,
					   y0 + qh, x0 + qw, y0,
					   GL_COLOR_BUFFER_BIT, GL_LINEAR);
			gl.BindFramebuffer(GL_READ_FRAMEBUFFER, 0);
		}
	}
	SDL_GL_SwapWindow(g_win);
	g_targets_dirty = 1;
	/* the frame's ring segment is free once the GPU has done this frame */
	if (g_seg_fence[g_seg])
		gl.DeleteSync(g_seg_fence[g_seg]);
	g_seg_fence[g_seg] = gl.FenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
	seg_enter((g_seg + 1) % FRAMES);
	g_frame++;
	if (g_prof) {
		prof_frame();
		if (gl.GetQueryObjectui64v) {
			uint32_t q = g_frame % FRAMES;
			gl.BeginQuery(GL_TIME_ELAPSED, g_tq[q]);
			g_tq_used[q] = 1, query_open = 1;
		}
	}
}

void g9_overlay(G9Tex *backbuffer)
{
	(void)backbuffer;
}

void g9_hud(G9Tex *backbuffer, const uint8_t *rgba, int w, int h, int changed,
	    void (*place)(int sw, int sh, int w, int h, int *x, int *y,
			  int *scale))
{
	(void)backbuffer, (void)rgba, (void)w, (void)h, (void)changed,
		(void)place;
}

void g9_resize(uint32_t w, uint32_t h)
{
	(void)w, (void)h; /* the present scales into whatever the window is */
}

void (*g9_pace_hook)(uint32_t fps);
uint64_t g9_pace_refresh_ns(void)
{
	return 0;
}

/* the navmesh overlay (navdraw.c, compiled into the Metal back end): not drawn here */
volatile int navdraw_on;
int navdraw_key(int sc, int down, int shift)
{
	(void)sc, (void)down, (void)shift;
	return 0;
}

#include "touch.h"
void gfx_set_touch_shapes(const GfxTouchShape *shapes, int n)
{
	(void)shapes, (void)n;
}

/* --- the calls: commands for the GL thread ---------------------------------- */

/* runs fn(arg) on the GL thread and waits for it */
typedef struct SyncArg {
	void (*fn)(void *);
	void *arg;
	volatile int done;
} SyncArg;

static void sync_op(void *p)
{
	SyncArg *a = *(SyncArg **)p;
	if (a->fn)
		a->fn(a->arg);
	SDL_LockMutex(g_qlock);
	a->done = 1;
	SDL_BroadcastCondition(g_qdone);
	SDL_UnlockMutex(g_qlock);
}

static void run_sync(void (*fn)(void *), void *arg)
{
	SyncArg a = { fn, arg, 0 };
	SyncArg **p = (SyncArg **)cmd_new(sync_op, sizeof *p);
	*p = &a;
	uint64_t t0 = g_prof ? now_ns() : 0;
	cmd_push(p);
	SDL_LockMutex(g_qlock);
	while (!a.done)
		SDL_WaitCondition(g_qdone, g_qlock);
	SDL_UnlockMutex(g_qlock);
	if (g_prof)
		g_t_sync += now_ns() - t0, g_n_sync++;
}

void g9_tex_destroy(G9Tex *t)
{
	if (t)
		cmd_ptr(tex_free_now, t);
}

void g9_tex_upload(G9Tex *t, uint32_t face, uint32_t level, uint32_t x,
		   uint32_t y, uint32_t z, uint32_t w, uint32_t h, uint32_t d,
		   const void *src, uint32_t pitch, uint32_t slice)
{
	if (!t || level >= t->levels || t->f.depth || !w || !h || !d)
		return;
	uint32_t rows = t->f.block ? (h + 3) / 4 : h;
	uint32_t row = t->f.block ? ((w + 3) / 4) * t->f.block : w * t->f.texel;
	/* repacked tightly: the GL thread reads it with pitch row */
	Upload *u = (Upload *)cmd_new(upload_op,
				      sizeof *u + (size_t)row * rows * d);
	*u = (Upload){ t, face, level, x, y, z, w, h, d, row, row * rows };
	for (uint32_t k = 0; k < d; ++k)
		for (uint32_t r = 0; r < rows; ++r)
			memcpy(u->data + ((size_t)k * rows + r) * row,
			       (const uint8_t *)src + (size_t)k * slice +
				       (size_t)r * pitch,
			       row);
	cmd_push(u);
}

void g9_tex_gen_mips(G9Tex *t)
{
	if (t && t->levels > 1 && !t->f.block && !t->f.depth)
		cmd_ptr(gen_mips_op, t);
}

typedef struct ReadArg {
	G9Tex *t;
	uint32_t face, level, pitch;
	void *dst;
} ReadArg;

static void read_op(void *p)
{
	ReadArg *a = (ReadArg *)p;
	do_tex_read(a->t, a->face, a->level, a->dst, a->pitch);
}

void g9_tex_read(G9Tex *t, uint32_t face, uint32_t level, void *dst,
		 uint32_t pitch)
{
	if (!t || !g_ctx || level >= t->levels || t->f.depth || t->f.block)
		return;
	ReadArg a = { t, face, level, pitch, dst };
	run_sync(read_op, &a);
}

G9Buf *g9_buf_create(uint32_t size)
{
	if (!g_ctx)
		return NULL;
	G9Buf *b = (G9Buf *)calloc(1, sizeof *b);
	b->size = size ? size : 16;
	return b;
}

void g9_buf_destroy(G9Buf *b)
{
	if (b)
		cmd_ptr(buf_free_now, b);
}

void g9_buf_upload(G9Buf *b, uint32_t offset, const void *data, uint32_t size)
{
	if (!b || offset >= b->size)
		return;
	if (offset + size > b->size)
		size = b->size - offset;
	if (!size)
		return;
	BufUp *u = (BufUp *)cmd_new(buf_upload_op, sizeof *u + size);
	*u = (BufUp){ b, offset, size };
	memcpy(u->data, data, size);
	cmd_push(u);
}

void g9_shader_destroy(G9Shader *s)
{
	if (s)
		cmd_ptr(shader_free, s);
}

typedef struct TargetsArg {
	G9Tex *rt[G9_MAX_RT], *ds;
	uint8_t face[G9_MAX_RT], level[G9_MAX_RT];
} TargetsArg;

static void targets_op(void *p)
{
	TargetsArg *a = (TargetsArg *)p;
	do_set_targets(a->rt, a->face, a->level, a->ds);
}

void g9_set_targets(G9Tex *const color[G9_MAX_RT],
		    const uint8_t face[G9_MAX_RT],
		    const uint8_t level[G9_MAX_RT], G9Tex *depth)
{
	TargetsArg *a = (TargetsArg *)cmd_new(targets_op, sizeof *a);
	memcpy(a->rt, color, sizeof a->rt);
	memcpy(a->face, face, sizeof a->face);
	memcpy(a->level, level, sizeof a->level);
	a->ds = depth;
	cmd_push(a);
}

typedef struct ClearArg {
	uint32_t nrects, flags, color, stencil;
	float z;
	G9Viewport vp;
	int32_t scissor[4], has_scissor;
	int32_t rects[];
} ClearArg;

static void clear_op(void *p)
{
	ClearArg *a = (ClearArg *)p;
	do_clear(a->nrects, a->rects, a->flags, a->color, a->z, a->stencil,
		 &a->vp, a->has_scissor ? a->scissor : NULL);
}

void g9_clear(uint32_t nrects, const int32_t *rects, uint32_t flags,
	      uint32_t color, float z, uint32_t stencil, const G9Viewport *vp,
	      const int32_t *scissor)
{
	if (!g_ctx)
		return;
	ClearArg *a = (ClearArg *)cmd_new(clear_op, sizeof *a + 16ull * nrects);
	a->nrects = nrects, a->flags = flags, a->color = color,
	a->stencil = stencil, a->z = z, a->vp = *vp;
	a->has_scissor = scissor != NULL;
	if (scissor)
		memcpy(a->scissor, scissor, sizeof a->scissor);
	if (nrects)
		memcpy(a->rects, rects, 16ull * nrects);
	cmd_push(a);
}

typedef struct StretchArg {
	G9Tex *src, *dst;
	uint32_t sface, slevel, dface, dlevel;
	int32_t sr[4], dr[4];
	int has_sr, has_dr, linear;
} StretchArg;

static void stretch_op(void *p)
{
	StretchArg *a = (StretchArg *)p;
	do_stretch(a->src, a->sface, a->slevel, a->has_sr ? a->sr : NULL,
		   a->dst, a->dface, a->dlevel, a->has_dr ? a->dr : NULL,
		   a->linear);
}

void g9_stretch(G9Tex *src, uint32_t sface, uint32_t slevel,
		const int32_t sr[4], G9Tex *dst, uint32_t dface,
		uint32_t dlevel, const int32_t dr[4], int linear)
{
	if (!src || !dst || !g_ctx || slevel >= src->levels ||
	    dlevel >= dst->levels)
		return;
	StretchArg *a = (StretchArg *)cmd_new(stretch_op, sizeof *a);
	*a = (StretchArg){ src,	  dst,	 sface,	     slevel,	 dface, dlevel,
			   { 0 }, { 0 }, sr != NULL, dr != NULL, linear };
	if (sr)
		memcpy(a->sr, sr, sizeof a->sr);
	if (dr)
		memcpy(a->dr, dr, sizeof a->dr);
	cmd_push(a);
}

typedef struct FillArg {
	G9Tex *t;
	uint32_t face, level, color;
	int32_t rect[4];
	int has_rect;
} FillArg;

static void fill_op(void *p)
{
	FillArg *a = (FillArg *)p;
	do_fill(a->t, a->face, a->level, a->has_rect ? a->rect : NULL,
		a->color);
}

void g9_fill(G9Tex *t, uint32_t face, uint32_t level, const int32_t rect[4],
	     uint32_t color)
{
	if (!t || !g_ctx)
		return;
	FillArg *a = (FillArg *)cmd_new(fill_op, sizeof *a);
	*a = (FillArg){ t, face, level, color, { 0 }, rect != NULL };
	if (rect)
		memcpy(a->rect, rect, sizeof a->rect);
	cmd_push(a);
}

/*
 * A draw's command: the G9Draw, then the constant sets that changed since the
 * last draw and the bytes of client streams and indices. Its pointers are
 * set to those copies on the GL thread.
 */
typedef struct DrawArg {
	G9Draw d;
	uint32_t has_vs, has_ps; /* offsets of the constants, or 0 */
	uint32_t stream_at[G9_MAX_STREAMS]; /* offsets of client streams, or 0 */
	uint32_t idata_at;
	uint32_t pad;
	uint8_t extra[];
} DrawArg;

static SmGlslVsConsts g_cvs,
	g_wvs; /* the caller's last sent, the GL thread's current */
static SmGlslPsConsts g_cps, g_wps;
static int g_consts_sent;

static void draw_op(void *p)
{
	DrawArg *a = (DrawArg *)p;
	G9Draw *d = &a->d;
	if (a->has_vs)
		memcpy(&g_wvs, a->extra + a->has_vs - 1, sizeof g_wvs);
	if (a->has_ps)
		memcpy(&g_wps, a->extra + a->has_ps - 1, sizeof g_wps);
	d->vsc = &g_wvs.c[0][0], d->vsi = &g_wvs.i[0][0], d->vsb = g_wvs.b;
	d->psc = &g_wps.c[0][0], d->psi = &g_wps.i[0][0], d->psb = g_wps.b;
	for (uint32_t s = 0; s < G9_MAX_STREAMS; ++s)
		if (a->stream_at[s])
			d->stream[s].data = a->extra + a->stream_at[s] - 1;
	if (a->idata_at)
		d->idata = a->extra + a->idata_at - 1 -
			   (size_t)d->first * d->index_size;
	do_draw(d);
}

void g9_draw(const G9Draw *d)
{
	if (!g_ctx || !d->vs || !d->ps || !d->count || !d->vp.w || !d->vp.h)
		return;
	SmGlslVsConsts vs;
	memcpy(vs.c, d->vsc, sizeof vs.c);
	memcpy(vs.i, d->vsi, sizeof vs.i);
	memcpy(vs.b, d->vsb, sizeof vs.b);
	SmGlslPsConsts ps;
	memcpy(ps.c, d->psc, sizeof ps.c);
	memcpy(ps.i, d->psi, sizeof ps.i);
	memcpy(ps.b, d->psb, sizeof ps.b);
	int send_vs = !g_consts_sent || memcmp(&vs, &g_cvs, sizeof vs);
	int send_ps = !g_consts_sent || memcmp(&ps, &g_cps, sizeof ps);
	g_consts_sent = 1;
	uint32_t n;
	draw_prim(d->prim, d->count, &n);
	size_t extra = (send_vs ? sizeof vs : 0) + (send_ps ? sizeof ps : 0);
	for (uint32_t s = 0; s < G9_MAX_STREAMS; ++s)
		if (!d->stream[s].buf && d->stream[s].data)
			extra += d->stream[s].size + 16;
	int copy_idx = d->index_size &&
		       (!d->ibuf || d->ibuf_offset % d->index_size) && d->idata;
	if (copy_idx)
		extra += (size_t)n * d->index_size + 16;
	DrawArg *a = (DrawArg *)cmd_new(draw_op, sizeof *a + extra);
	memset(a, 0, sizeof *a);
	a->d = *d;
	uint32_t at = 0;
	if (send_vs)
		memcpy(a->extra + at, &vs, sizeof vs),
			a->has_vs = at + 1, at += sizeof vs, g_cvs = vs;
	if (send_ps)
		memcpy(a->extra + at, &ps, sizeof ps),
			a->has_ps = at + 1, at += sizeof ps, g_cps = ps;
	for (uint32_t s = 0; s < G9_MAX_STREAMS; ++s)
		if (!d->stream[s].buf && d->stream[s].data) {
			at = (at + 15) & ~15u;
			memcpy(a->extra + at, d->stream[s].data,
			       d->stream[s].size);
			a->stream_at[s] = at + 1;
			at += d->stream[s].size;
		}
	if (copy_idx) {
		at = (at + 15) & ~15u;
		memcpy(a->extra + at,
		       (const uint8_t *)d->idata +
			       (size_t)d->first * d->index_size,
		       (size_t)n * d->index_size);
		a->idata_at = at + 1;
	}
	cmd_push(a);
}

static void present_op(void *p)
{
	do_present((G9Tex *)((PtrArg *)p)->p);
	SDL_LockMutex(g_qlock);
	g_frames_out++;
	SDL_BroadcastCondition(g_qdone);
	SDL_UnlockMutex(g_qlock);
}

void g9_present(G9Tex *bb)
{
	if (!g_ctx)
		return;
	cmd_ptr(present_op, bb);
	/*
	 * Two frames may wait behind the one the GL thread works on. The swap
	 * blocks the GL thread until the display's refresh; with less room
	 * the game would wait on that too and miss the next refresh.
	 */
	uint64_t t0 = g_prof ? now_ns() : 0;
	SDL_LockMutex(g_qlock);
	g_frames_in++;
	while (g_frames_in - g_frames_out > FRAMES - 1)
		SDL_WaitCondition(g_qdone, g_qlock);
	SDL_UnlockMutex(g_qlock);
	if (g_prof)
		g_t_wait += now_ns() - t0;
}

static void finish_op(void *p)
{
	(void)p;
	gl.Finish();
}

void g9_finish(void)
{
	if (g_ctx)
		run_sync(finish_op, NULL);
}

/* --- init -------------------------------------------------------------------------------- */

static int has_ext(const char *name)
{
	GLint n = 0;
	gl.GetIntegerv(GL_NUM_EXTENSIONS, &n);
	for (GLint i = 0; i < n; ++i) {
		const char *e =
			(const char *)gl.GetStringi(GL_EXTENSIONS, (GLuint)i);
		if (e && !strcmp(e, name))
			return 1;
	}
	return 0;
}

static void GLAPI_CALL debug_cb(GLenum source, GLenum type, GLuint id,
				GLenum sev, GLsizei len, const GLchar *msg,
				const void *user)
{
	(void)source, (void)type, (void)id, (void)len, (void)user;
	if (sev != 0x826B) /* not NOTIFICATION */
		rt_log("[gl] %s\n", msg);
}

static void cache_dir_init(void)
{
	const char *d = getenv("XIV_GL_CACHE");
	if (d && !*d)
		return;
	if (d)
		snprintf(g_cache_dir, sizeof g_cache_dir, "%s", d);
	else {
#if defined(__APPLE__)
		const char *home = getenv("HOME");
		if (!home)
			return;
		char p[900];
		snprintf(p, sizeof p, "%s/Library/Caches/FFXIV", home);
		mkdir(p, 0755);
		snprintf(g_cache_dir, sizeof g_cache_dir, "%s/gl", p);
#else
		char *pref = SDL_GetPrefPath("", "ffxiv");
		if (!pref)
			return;
		snprintf(g_cache_dir, sizeof g_cache_dir, "%sgl", pref);
		SDL_free(pref);
#endif
	}
#if defined(_WIN32)
	mkdir(g_cache_dir);
#else
	mkdir(g_cache_dir, 0755);
#endif
}

typedef struct CtxArgs {
	SDL_Window *w;
	SDL_GLContext c;
} CtxArgs;

static void ctx_make(void *p)
{
	CtxArgs *a = (CtxArgs *)p;
	a->c = SDL_GL_CreateContext(a->w);
	if (a->c && !SDL_IsMainThread())
		return;
	if (a->c) /* current on the render thread only */
		SDL_GL_MakeCurrent(a->w, NULL);
}

static SDL_GLContext context_try(int es, int major, int minor)
{
	SDL_GL_ResetAttributes();
	SDL_GL_SetAttribute(SDL_GL_CONTEXT_PROFILE_MASK,
			    es ? SDL_GL_CONTEXT_PROFILE_ES :
				 SDL_GL_CONTEXT_PROFILE_CORE);
	SDL_GL_SetAttribute(SDL_GL_CONTEXT_MAJOR_VERSION, major);
	SDL_GL_SetAttribute(SDL_GL_CONTEXT_MINOR_VERSION, minor);
	SDL_GL_SetAttribute(SDL_GL_DOUBLEBUFFER, 1);
	SDL_GL_SetAttribute(SDL_GL_DEPTH_SIZE, 0);
	SDL_GL_SetAttribute(SDL_GL_STENCIL_SIZE, 0);
	if (!es)
		SDL_GL_SetAttribute(
			SDL_GL_CONTEXT_FLAGS,
			SDL_GL_CONTEXT_FORWARD_COMPATIBLE_FLAG |
				(g_debug ? SDL_GL_CONTEXT_DEBUG_FLAG : 0));
	/* macOS makes contexts on its main thread; the context is then current here */
	CtxArgs a = { g_win, NULL };
	sdl_main_run(ctx_make, &a);
	return a.c;
}

static volatile int g_init_state; /* 1 ready, -1 failed */
static int gl_main(void *arg);

int g9_init(void *sdl_window, int vsync)
{
	g_win = (SDL_Window *)sdl_window;
	g_prof = getenv("XIV_GL_PROF") ? atoi(getenv("XIV_GL_PROF")) : 0;
	g_debug = getenv("XIV_GL_DEBUG") && strcmp(getenv("XIV_GL_DEBUG"), "0");
	g_dump_dir = getenv("XIV_GL_DUMP");
	const char *want = getenv("XIV_GL");
#if defined(__ANDROID__)
	int es_first = 1;
#else
	int es_first = want && !strcmp(want, "es");
#endif
	static const int desk[][2] = { { 4, 6 }, { 4, 5 }, { 4, 3 }, { 4, 1 } };
	static const int es[][2] = { { 3, 2 }, { 3, 1 }, { 3, 0 } };
	for (int pass = 0; pass < 2 && !g_ctx; ++pass) {
		int try_es = pass == 0 ? es_first : !es_first;
		int nv = try_es ? 3 : 4;
		for (int i = 0; i < nv && !g_ctx; ++i) {
			const int *v = try_es ? es[i] : desk[i];
			g_ctx = context_try(try_es, v[0], v[1]);
			if (g_ctx)
				g_es = try_es, g_ver = v[0] * 10 + v[1];
		}
	}
	if (!g_ctx) {
		rt_log("[gfx9] no OpenGL 4.1 or GL ES 3.0 context: %s\n",
		       SDL_GetError());
		return 0;
	}
	g_vsync = vsync;
	g_qlock = SDL_CreateMutex();
	g_qcond = SDL_CreateCondition();
	g_qdone = SDL_CreateCondition();
	g_smlock = SDL_CreateMutex();
	g_init_state = 0;
	SDL_Thread *th = SDL_CreateThread(gl_main, "gfx9 GL", NULL);
	if (!th)
		return 0;
	SDL_DetachThread(th);
	SDL_LockMutex(g_qlock);
	while (!g_init_state)
		SDL_WaitCondition(g_qdone, g_qlock);
	SDL_UnlockMutex(g_qlock);
	return g_init_state > 0;
}

/* the GL thread's setup: 1 when the device is usable */
static int gl_setup(void)
{
	if (!SDL_GL_MakeCurrent(g_win, g_ctx)) {
		rt_log("[gfx9] cannot make the GL context current: %s\n",
		       SDL_GetError());
		return 0;
	}
#define GL_LOAD(name, ret, params, optional)                        \
	gl.name = (PFN_gl##name)SDL_GL_GetProcAddress("gl" #name);  \
	if (!gl.name && !(optional)) {                              \
		rt_log("[gfx9] the GL driver lacks gl" #name "\n"); \
		return 0;                                           \
	}
	GL_FUNCS(GL_LOAD)
#undef GL_LOAD
	if (!gl.DrawElementsBaseVertex)
		gl.DrawElementsBaseVertex =
			(PFN_glDrawElementsBaseVertex)SDL_GL_GetProcAddress(
				"glDrawElementsBaseVertexEXT");
	if (!gl.DrawElementsInstancedBaseVertex || !gl.DrawElementsBaseVertex)
		gl.DrawElementsInstancedBaseVertex = NULL,
		gl.DrawElementsBaseVertex = NULL;
	if (!gl.ColorMaski)
		gl.ColorMaski = (PFN_glColorMaski)SDL_GL_GetProcAddress(
			"glColorMaskiEXT");
	if (!gl.BufferStorage)
		gl.BufferStorage = (PFN_glBufferStorage)SDL_GL_GetProcAddress(
			"glBufferStorageEXT");
	if (!gl.ClipControl)
		gl.ClipControl = (PFN_glClipControl)SDL_GL_GetProcAddress(
			"glClipControlEXT");
	if (!gl.GetQueryObjectui64v)
		gl.GetQueryObjectui64v =
			(PFN_glGetQueryObjectui64v)SDL_GL_GetProcAddress(
				"glGetQueryObjectui64vEXT");
	/* entry points a version or extension does not promise are dropped */
	if (g_es) {
		if (g_ver < 32 &&
		    !has_ext("GL_EXT_draw_elements_base_vertex") &&
		    !has_ext("GL_OES_draw_elements_base_vertex"))
			gl.DrawElementsBaseVertex = NULL,
			gl.DrawElementsInstancedBaseVertex = NULL;
		if (g_ver < 32 && !has_ext("GL_EXT_draw_buffers_indexed") &&
		    !has_ext("GL_OES_draw_buffers_indexed"))
			gl.ColorMaski = NULL;
		if (!has_ext("GL_EXT_buffer_storage"))
			gl.BufferStorage = NULL;
		if (!has_ext("GL_EXT_clip_control"))
			gl.ClipControl = NULL;
		if (g_ver < 32 && !has_ext("GL_EXT_copy_image") &&
		    !has_ext("GL_OES_copy_image"))
			gl.CopyImageSubData = NULL;
		if (!has_ext("GL_EXT_disjoint_timer_query"))
			gl.GetQueryObjectui64v = NULL;
		gl.PolygonMode = NULL;
	} else {
		if (g_ver < 44 && !has_ext("GL_ARB_buffer_storage"))
			gl.BufferStorage = NULL;
		if (g_ver < 45 && !has_ext("GL_ARB_clip_control"))
			gl.ClipControl = NULL;
		if (g_ver < 43 && !has_ext("GL_ARB_copy_image"))
			gl.CopyImageSubData = NULL;
		if (g_ver < 42 && !has_ext("GL_ARB_texture_storage"))
			gl.TexStorage2D = NULL, gl.TexStorage3D = NULL;
	}
	g_parallel = has_ext("GL_KHR_parallel_shader_compile") &&
		     gl.MaxShaderCompilerThreadsKHR;
	if (g_parallel)
		gl.MaxShaderCompilerThreadsKHR(0xFFFFFFFFu);
	g_bc = !g_es || has_ext("GL_EXT_texture_compression_s3tc") ||
	       has_ext("GL_EXT_texture_compression_dxt1");
	if (g_es && !has_ext("GL_EXT_texture_compression_s3tc"))
		g_bc = 0;
	g_rgtc = !g_es || has_ext("GL_EXT_texture_compression_rgtc");
	if (getenv("XIV_GL_NOBC") && strcmp(getenv("XIV_GL_NOBC"), "0"))
		g_bc = g_rgtc = 0;
	g_srgb_decode = has_ext("GL_EXT_texture_sRGB_decode");
	g_aniso = !g_es && g_ver >= 46 ?
			  1 :
			  has_ext("GL_EXT_texture_filter_anisotropic") ||
				  has_ext("GL_ARB_texture_filter_anisotropic");
	if (g_aniso)
		gl.GetFloatv(GL_MAX_TEXTURE_MAX_ANISOTROPY, &g_max_aniso);
	g_border = !g_es || g_ver >= 32 ||
		   has_ext("GL_EXT_texture_border_clamp") ||
		   has_ext("GL_OES_texture_border_clamp");
	g_mirror_once = !g_es &&
			(g_ver >= 44 ||
			 has_ext("GL_ARB_texture_mirror_clamp_to_edge") ||
			 has_ext("GL_EXT_texture_mirror_clamp"));
	g_clip_dist =
		!g_es; /* GLES: EXT_clip_cull_distance would need its own declarations */
	g_float_rt = !g_es || g_ver >= 32 ||
		     has_ext("GL_EXT_color_buffer_float");
	g_half_rt = g_float_rt || has_ext("GL_EXT_color_buffer_half_float");
	g_bgra_vertex = !g_es;
	gl.GetIntegerv(GL_UNIFORM_BUFFER_OFFSET_ALIGNMENT, &g_ubo_align);
	if (g_ubo_align < 16)
		g_ubo_align = 16;
	if (gl.ClipControl) {
		gl.ClipControl(GL_LOWER_LEFT, GL_ZERO_TO_ONE);
		g_clip_control = 1;
	}
	rt_log("[gfx9] OpenGL%s %d.%d: %s, %s (%s)\n", g_es ? " ES" : "",
	       g_ver / 10, g_ver % 10, (const char *)gl.GetString(GL_RENDERER),
	       (const char *)gl.GetString(GL_VERSION),
	       (const char *)gl.GetString(GL_VENDOR));
	rt_log("[gfx9] GL features: BC %d, RGTC %d, sRGB decode %d, clip control %d, clip planes %d, "
	       "buffer storage %d, base vertex %d, copy image %d, parallel compiles %d\n",
	       g_bc, g_rgtc, g_srgb_decode, g_clip_control, g_clip_dist,
	       gl.BufferStorage != NULL, gl.DrawElementsBaseVertex != NULL,
	       gl.CopyImageSubData != NULL, g_parallel);
	if (g_debug && gl.DebugMessageCallback) {
		gl.Enable(GL_DEBUG_OUTPUT);
		gl.Enable(GL_DEBUG_OUTPUT_SYNCHRONOUS);
		gl.DebugMessageCallback(debug_cb, NULL);
	}
#if defined(__APPLE__)
	/*
	 * SDL's swap interval on the Mac is a wait for the display link inside
	 * the swap. It falls into step with the game's own 60 fps limiter and
	 * holds both at 50. The window server composites GL windows, so
	 * nothing tears without it.
	 */
	SDL_GL_SetSwapInterval(0);
#else
	SDL_GL_SetSwapInterval(g_vsync ? 1 : 0);
#endif
	gl.GenVertexArrays(1, &g_vao);
	gl.BindVertexArray(g_vao);
	if (!g_es) {
		gl.Enable(GL_PROGRAM_POINT_SIZE);
		gl.Enable(GL_TEXTURE_CUBE_MAP_SEAMLESS);
	}
	if (g_clip_dist)
		for (int i = 0; i < 6; ++i)
			gl.Enable(GL_CLIP_DISTANCE0 + (GLenum)i);
	gl.Disable(GL_DITHER);
	gl.FrontFace(
		GL_CCW); /* D3D9's clockwise fronts, seen through the y flip */
	if (g_prof && gl.GetQueryObjectui64v)
		gl.GenQueries(FRAMES, g_tq);
	cache_dir_init();
	ring_init();
	uint8_t zero[4] = { 0 };
	g_dummy[0] =
		g9_tex_create(G9_TEX_2D, F_A8R8G8B8, 1, 1, 1, 1, G9_USE_SAMPLE);
	g_dummy[1] = g9_tex_create(G9_TEX_CUBE, F_A8R8G8B8, 1, 1, 1, 1,
				   G9_USE_SAMPLE);
	g_dummy[2] =
		g9_tex_create(G9_TEX_3D, F_A8R8G8B8, 1, 1, 1, 1, G9_USE_SAMPLE);
	upload_now(g_dummy[0], 0, 0, 0, 0, 0, 1, 1, 1, zero, 4, 4);
	for (uint32_t f = 0; f < 6; ++f)
		upload_now(g_dummy[1], f, 0, 0, 0, 0, 1, 1, 1, zero, 4, 4);
	upload_now(g_dummy[2], 0, 0, 0, 0, 0, 1, 1, 1, zero, 4, 4);
	return 1;
}

static int gl_main(void *arg)
{
	(void)arg;
	int ok = gl_setup();
	SDL_LockMutex(g_qlock);
	g_init_state = ok ? 1 : -1;
	SDL_BroadcastCondition(g_qdone);
	SDL_UnlockMutex(g_qlock);
	if (!ok)
		return 0;
	for (;;) {
		SDL_LockMutex(g_qlock);
		while (!g_qhead)
			SDL_WaitCondition(g_qcond, g_qlock);
		Cmd *c = g_qhead;
		g_qhead = g_qtail = NULL;
		SDL_UnlockMutex(g_qlock);
		while (c) {
			Cmd *n = c->next;
			c->fn(c + 1);
			free(c);
			c = n;
		}
	}
	return 0;
}
