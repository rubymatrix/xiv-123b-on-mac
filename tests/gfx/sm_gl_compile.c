/*
 * Compiles every D3D9 shader in a folder through the machine's own OpenGL
 * driver, as gfx9_gl.c does at run time: sm_glsl.c's GL dialect (or ES with
 * --es), with the defines gfx9_gl.c adds. glslang accepting the source is not
 * proof a driver will; this is.
 *
 *   build/sm_gl_compile <folder> [--es] [--opts]
 *
 * --opts also compiles the variants a draw can ask for (alpha test, shadow and
 * depth samplers, integer and BGRA vertex inputs, an extra varying).
 * Prints each failure with the driver's log, then the counts.
 */
#include <SDL3/SDL.h>
#include <dirent.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "gfx9_gl_api.h"
#include "sm_glsl.h"

static GlApi gl;
static char g_src[1 << 20];
static const char *g_defines = "";
static unsigned g_ok, g_bad;

static void compile(const char *name, const char *variant, const SmOpts *o,
		    const uint32_t *tok, size_t nt, int dialect)
{
	SmInfo info;
	char err[256];
	size_t n = sm_glsl_translate_dialect(tok, nt, o, &info, g_src,
					     sizeof g_src, err, sizeof err,
					     dialect);
	if (!n) {
		printf("FAIL %s%s: translation: %s\n", name, variant, err);
		g_bad++;
		return;
	}
	const char *nl = strchr(g_src, '\n');
	const char *parts[3] = { g_src, g_defines, nl + 1 };
	GLint lens[3] = { (GLint)(nl + 1 - g_src), -1, -1 };
	GLuint s = gl.CreateShader(info.pixel ? GL_FRAGMENT_SHADER :
						GL_VERTEX_SHADER);
	gl.ShaderSource(s, 3, parts, lens);
	gl.CompileShader(s);
	GLint ok = 0;
	gl.GetShaderiv(s, GL_COMPILE_STATUS, &ok);
	if (ok) {
		g_ok++;
	} else {
		char log[1024];
		gl.GetShaderInfoLog(s, sizeof log, NULL, log);
		printf("FAIL %s%s: %s\n", name, variant, log);
		g_bad++;
	}
	gl.DeleteShader(s);
}

int main(int argc, char **argv)
{
	if (argc < 2) {
		fprintf(stderr, "usage: %s <shader folder> [--es] [--opts]\n",
			argv[0]);
		return 2;
	}
	int es = 0, opts = 0;
	for (int i = 2; i < argc; ++i)
		es |= !strcmp(argv[i], "--es"),
			opts |= !strcmp(argv[i], "--opts");
	if (!SDL_Init(SDL_INIT_VIDEO))
		return fprintf(stderr, "SDL: %s\n", SDL_GetError()), 1;
	SDL_GL_SetAttribute(SDL_GL_CONTEXT_PROFILE_MASK,
			    es ? SDL_GL_CONTEXT_PROFILE_ES :
				 SDL_GL_CONTEXT_PROFILE_CORE);
	SDL_GL_SetAttribute(SDL_GL_CONTEXT_MAJOR_VERSION, es ? 3 : 4);
	SDL_GL_SetAttribute(SDL_GL_CONTEXT_MINOR_VERSION, es ? 0 : 1);
	if (!es)
		SDL_GL_SetAttribute(SDL_GL_CONTEXT_FLAGS,
				    SDL_GL_CONTEXT_FORWARD_COMPATIBLE_FLAG);
	SDL_Window *w = SDL_CreateWindow("sm_gl_compile", 64, 64,
					 SDL_WINDOW_OPENGL | SDL_WINDOW_HIDDEN);
	SDL_GLContext c = w ? SDL_GL_CreateContext(w) : NULL;
	if (!c)
		return fprintf(stderr, "no GL context: %s\n", SDL_GetError()),
		       1;
#define GL_LOAD(name, ret, params, optional) \
	gl.name = (PFN_gl##name)SDL_GL_GetProcAddress("gl" #name);
	GL_FUNCS(GL_LOAD)
#undef GL_LOAD
	printf("%s\n", (const char *)gl.GetString(GL_VERSION));
	/* what gfx9_gl.c adds without glClipControl, and on ES without clip planes */
	g_defines =
		es ? "#define SM_NO_CLIP_DISTANCE\n#define SM_GL_DEPTH_NEG1\n" :
		     "#define SM_GL_DEPTH_NEG1\n";
	int dialect = es ? SM_GLSL_ES : SM_GLSL_GL;
	DIR *d = opendir(argv[1]);
	if (!d)
		return perror(argv[1]), 2;
	struct dirent *e;
	static uint32_t tok[1 << 18];
	while ((e = readdir(d))) {
		size_t n = strlen(e->d_name);
		if (n < 5 || strcmp(e->d_name + n - 4, ".bin"))
			continue;
		char path[1024];
		snprintf(path, sizeof path, "%s/%s", argv[1], e->d_name);
		FILE *f = fopen(path, "rb");
		if (!f)
			continue;
		size_t nt = fread(tok, 4, sizeof tok / 4, f);
		fclose(f);
		SmOpts o = { 0 };
		SmInfo info;
		if (!sm_glsl_info(tok, nt, &info)) {
			printf("FAIL %s: not a shader the translator takes\n",
			       e->d_name);
			g_bad++;
			continue;
		}
		compile(e->d_name, "", &o, tok, nt, dialect);
		if (!opts)
			continue;
		if (info.pixel) {
			o.alpha_func = 5;
			for (unsigned s = 0; s < 16; ++s)
				if (info.sampler[s] == 2)
					o.shadow_mask |= (uint16_t)(1u << s);
			o.no_depth_out = 1;
			compile(e->d_name, " (alpha test, shadow)", &o, tok, nt,
				dialect);
			memset(&o, 0, sizeof o);
			for (unsigned s = 0; s < 16; ++s)
				if (info.sampler[s] == 2)
					o.depth_mask |= (uint16_t)(1u << s);
			compile(e->d_name, " (depth reads)", &o, tok, nt,
				dialect);
		} else {
			for (unsigned r = 0; r < 16; ++r)
				o.attr_int[r] = (uint8_t)(1 + r % 5);
			o.vs_extra[o.nvs_extra++] =
				(SmDecl){ SM_TEXCOORD, 9, 0, 1 };
			compile(e->d_name, " (integer and BGRA inputs)", &o,
				tok, nt, dialect);
		}
	}
	closedir(d);
	printf("compiled %u, failed %u\n", g_ok, g_bad);
	return g_bad ? 1 : 0;
}
