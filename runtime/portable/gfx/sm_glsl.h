/*
 * Direct3D 9 shader bytecode (vs/ps 2.0, 2.x, 3.0) to GLSL 450 for Vulkan,
 * to be compiled to SPIR-V with glslang. Parsing and D3D9 rules are
 * sm_msl.c's; only the output language and interface layout differ.
 *
 * The types (SmInfo, SmOpts, SmAux, SmDecl, the usages) are sm_msl.h's and
 * mean the same here. A back end fills SmOpts and SmAux exactly as
 * gfx9_metal.m does. Function names differ from sm_msl.c's, so both
 * translators can link into one program.
 *
 * One call translates one shader into one GLSL source with main(). The Vulkan interface:
 *
 *   descriptor set 0 (SM_GLSL_SET_UBO), uniform buffers in std140 layout, best as
 *   VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC so one set serves every draw:
 *     binding 0  SM_GLSL_UBO_VS, vertex stage. SmGlslVsConsts: 256 float4 constants (c#), then 16
 *                int4 (i#), then 16 uint (b#, nonzero is true; the shader reads them as uvec4[4], the
 *                same bytes). These are d->vsc, d->vsi and d->vsb of a G9Draw copied one after the
 *                other, 4416 bytes.
 *     binding 1  SM_GLSL_UBO_PS, fragment stage. SmGlslPsConsts: 224 float4, 16 int4, 16 uint
 *                (d->psc, d->psi, d->psb), 3904 bytes.
 *     binding 2  SM_GLSL_UBO_AUX, both stages. SmAux as it is (224 bytes): the half-pixel offset,
 *                the alpha reference, the sampler LOD biases, the user clip planes and the render
 *                scale for vPos. Metal's buffers SM_BUF_FLOAT, SM_BUF_INT, SM_BUF_BOOL and SM_BUF_AUX
 *                hold the same bytes.
 *   descriptor set 1 (SM_GLSL_SET_TEX), one VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER per sampler:
 *     binding s       pixel sampler s# (0-15): G9Draw.tex[s] and samp[s]
 *     binding 16 + s  vertex sampler s# (0-3), D3DVERTEXTEXTURESAMPLER0-3: G9Draw.tex[16 + s]
 *     Only the samplers a shader declares (SmInfo.sampler) are in its source, typed from dcl: 2D
 *     sampler2D, cube samplerCube, volume sampler3D. A 2D sampler in SmOpts.shadow_mask is a
 *     sampler2DShadow (the image view of a depth format, the VkSampler with compareEnable and
 *     VK_COMPARE_OP_LESS_OR_EQUAL, as gfx9_metal.m makes it); one in SmOpts.depth_mask is a plain
 *     sampler2D on the depth aspect whose red channel is replicated to all four components.
 *   vertex inputs   v# is layout(location = #): SmInfo.in[i].reg, with the usage and index it was
 *                   declared with, as Metal's [[attribute(#)]]. The type is vec4, or ivec4 / uvec4
 *                   for SmOpts.attr_int 1 / 2 (a VK_FORMAT_*_SINT / *_UINT format), or one uint
 *                   (VK_FORMAT_R32_UINT) for 3 (UDEC3) and 4 (DEC3N), unpacked in the shader.
 *   varyings        one vec4 per D3D semantic at a fixed location, sm_glsl_location(usage, index), the
 *                   same in every vertex and pixel shader, so any pair links. POSITION0 is gl_Position
 *                   and gl_FragCoord, PSIZE is gl_PointSize. SM2's oT#/oD#/oFog and t#/v# are
 *                   TEXCOORD#, COLOR# and FOG0. A pixel shader may read a semantic the vertex shader
 *                   does not write: translate the vertex shader again with it in SmOpts.vs_extra
 *                   (written 0), as on Metal. The table: TEXCOORD0-15 at 0-15, COLOR0-3 at 16-19,
 *                   FOG0 20, NORMAL0-1 21-22, TANGENT0 23, BINORMAL0 24, POSITION1-2 25-26,
 *                   BLENDWEIGHT0 27, BLENDINDICES0 28, DEPTH0 29; any other semantic fails the
 *                   translation. The game's shaders use TEXCOORD0-7, COLOR0-1, NORMAL0 and FOG0.
 *   pixel outputs   oC# is layout(location = #); oDepth is gl_FragDepth.
 *
 * Positions:
 * - Depth: D3D9 and Vulkan both take clip-space z from 0 to 1, so z passes
 *   through.
 * - Pixel centres: D3D9 puts them on integer coordinates, Vulkan (like
 *   Metal) on half-integers. The vertex shader moves x and y by
 *   SmAux.half_pixel * w in D3D9's clip space, as on Metal, so the host fills
 *   half_pixel as gfx9_metal.m does (1/width, -1/height of the viewport).
 * - Y: Vulkan's clip space points y down, D3D9's up, so the vertex shader
 *   then negates gl_Position.y. The image lands in the framebuffer as D3D9
 *   lays it out (row 0 at the top, also v = 0 when a target is sampled).
 *   The viewport is D3D9's, with a positive height; no negative-height
 *   viewport is wanted.
 * - gl_FragCoord matches D3D9's window coordinates (vPos subtracts the half
 *   pixel back).
 * - Winding is D3D9's too, as on Metal: clockwise front faces are
 *   VK_FRONT_FACE_CLOCKWISE, D3DCULL_CW culls VK_CULL_MODE_FRONT_BIT and
 *   D3DCULL_CCW culls VK_CULL_MODE_BACK_BIT.
 *
 * sRGB and blending are not in the shaders. As on Metal, a sampler with
 * D3DSAMP_SRGBTEXTURE reads through an sRGB view of the image.
 * D3DRS_SRGBWRITEENABLE is not applied: both back ends key pipelines by it
 * but draw to the plain target. The alpha test uses SmOpts.alpha_func and
 * SmAux.alpha_ref.
 *
 * User clip planes write gl_ClipDistance[6], which needs the
 * shaderClipDistance feature. For a device without it, compile vertex
 * shaders with -DSM_NO_CLIP_DISTANCE to leave them out.
 *
 * Every vertex shader writes gl_PointSize (1, or its PSIZE), which Vulkan needs for point lists.
 */
#pragma once

#include <stddef.h>
#include <stdint.h>

#include "sm_msl.h"

#define SM_GLSL_SET_UBO 0
#define SM_GLSL_UBO_VS 0
#define SM_GLSL_UBO_PS 1
#define SM_GLSL_UBO_AUX 2
#define SM_GLSL_SET_TEX 1
#define SM_GLSL_TEX_PS(s) (s)
#define SM_GLSL_TEX_VS(s) (16 + (s))
#define SM_GLSL_VARYINGS \
	32 /* locations sm_glsl_location returns: 0 to SM_GLSL_VARYINGS - 1 */

/* The two constant buffers as C structures (std140 makes these exact). */
typedef struct SmGlslVsConsts {
	float c[256][4];
	int32_t i[16][4];
	uint32_t b[16];
} SmGlslVsConsts;

typedef struct SmGlslPsConsts {
	float c[224][4];
	int32_t i[16][4];
	uint32_t b[16];
} SmGlslPsConsts;

/* The location of a semantic between the stages, or -1 for one no location is kept for (POSITION0
 * and PSIZE are built-ins). */
int sm_glsl_location(unsigned usage, unsigned index);
/* As sm_info: parses the declarations into info; 0 if the tokens are not a shader this takes. */
int sm_glsl_info(const uint32_t *tokens, size_t ntokens, SmInfo *info);
/* The whole translation into out (NUL-terminated). Returns the length, or 0 with a reason in err.
 * info->pixel says which glslang stage it is (frag or vert). Callers serialise translations. */
size_t sm_glsl_translate(const uint32_t *tokens, size_t ntokens,
			 const SmOpts *opts, SmInfo *info, char *out,
			 size_t cap, char *err, size_t errcap);

/*
 * The output language: Vulkan GLSL 450 (what sm_glsl_translate gives), desktop
 * GLSL 4.10 core, or GLSL ES 3.00. The GL forms have no descriptor sets:
 *   uniform blocks  SmVs, SmPs and SmAux (std140, as above); the host gives
 *                   them binding points with glUniformBlockBinding
 *   samplers        pixel s# is "sp#", vertex s# "sv#"; the host points each at
 *                   texture unit SM_GLSL_TEX_PS(s) or SM_GLSL_TEX_VS(s)
 *   varyings        "vr<location>" in both stages (ES 3.0 links by name), so any pair links
 *   vertex inputs   layout(location = #), as in Vulkan
 * The host prepends nothing; it may compile with these defined (after #version,
 * so it splices them in after the first line):
 *   SM_NO_CLIP_DISTANCE  no user clip planes (GLES without EXT_clip_cull_distance)
 *   SM_GL_DEPTH_NEG1     map D3D's 0..1 clip z to GL's -1..1 (no glClipControl)
 * Positions, y and winding are as in Vulkan: gl_Position.y is negated, so row 0 of
 * every target is D3D's top row and only the present flips. GL's window y points
 * up where Vulkan's points down, so D3D's clockwise front faces are GL_CCW.
 */
enum { SM_GLSL_VK, SM_GLSL_GL, SM_GLSL_ES };
/* SmOpts.attr_int for a D3DCOLOR input fed as RGBA8 (GLES has no BGRA vertex format): the shader
 * swaps red and blue back. sm_glsl.c only. */
#define SM_ATTR_BGRA 5
size_t sm_glsl_translate_dialect(const uint32_t *tokens, size_t ntokens,
				 const SmOpts *opts, SmInfo *info, char *out,
				 size_t cap, char *err, size_t errcap,
				 int dialect);
