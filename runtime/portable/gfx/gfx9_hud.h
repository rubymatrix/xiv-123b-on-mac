/*
 * The test plugin's on-screen overlay (plugins/xivtest), the drawing: part of
 * gfx9_metal.m, included after gfx9_navdraw.h. g9_hud puts an RGBA image
 * (straight alpha) where the plugin places it, scaled up by whole steps so its
 * 8x8 text stays sharp, and uploads the image only when it changed.
 */

static const char HUD_MSL[] =
	"#include <metal_stdlib>\nusing namespace metal;\n"
	"struct HO { float4 p [[position]]; float2 uv; };\n"
	"vertex HO hud_v(uint vid [[vertex_id]], constant float4& r [[buffer(0)]]) {\n"
	"  float2 c = float2(vid & 1, vid >> 1); HO o;\n"
	"  o.p = float4(r.x + c.x * r.z, r.y - c.y * r.w, 0, 1); o.uv = c; return o; }\n"
	"fragment float4 hud_f(HO i [[stage_in]], texture2d<float> t [[texture(0)]]) {\n"
	"  constexpr sampler s(filter::nearest); return t.sample(s, i.uv); }\n";

static struct {
	id<MTLRenderPipelineState> pipe;
	MTLPixelFormat format;
	id<MTLTexture> tex;
	int w, h;
} g_hud;

static int hud_pipe(MTLPixelFormat f)
{
	if (g_hud.pipe && g_hud.format == f)
		return 1;
	NSError *err = nil;
	id<MTLLibrary> lib = [g_dev newLibraryWithSource:@(HUD_MSL)
						 options:nil
						   error:&err];
	if (!lib) {
		rt_log("[hud] shader: %s\n",
		       err.localizedDescription.UTF8String);
		return 0;
	}
	MTLRenderPipelineDescriptor *d =
		[[MTLRenderPipelineDescriptor alloc] init];
	d.vertexFunction = [lib newFunctionWithName:@"hud_v"];
	d.fragmentFunction = [lib newFunctionWithName:@"hud_f"];
	d.colorAttachments[0].pixelFormat = f;
	d.colorAttachments[0].blendingEnabled = YES;
	d.colorAttachments[0].sourceRGBBlendFactor = MTLBlendFactorSourceAlpha;
	d.colorAttachments[0].destinationRGBBlendFactor =
		MTLBlendFactorOneMinusSourceAlpha;
	d.colorAttachments[0].sourceAlphaBlendFactor = MTLBlendFactorZero;
	d.colorAttachments[0].destinationAlphaBlendFactor = MTLBlendFactorOne;
	[g_hud.pipe release];
	g_hud.pipe = [g_dev newRenderPipelineStateWithDescriptor:d error:&err];
	[d release];
	[lib release];
	g_hud.format = f;
	if (!g_hud.pipe)
		rt_log("[hud] pipeline: %s\n",
		       err.localizedDescription.UTF8String);
	return g_hud.pipe != nil;
}

void g9_hud(G9Tex *bb, const uint8_t *rgba, int w, int h, int changed,
	    void (*place)(int sw, int sh, int w, int h, int *x, int *y,
			  int *scale))
{
	if (!bb || !bb->tex || !rgba || w <= 0 || h <= 0)
		return;
	@autoreleasepool {
		if (!hud_pipe(bb->tex.pixelFormat))
			return;
		if (!g_hud.tex || g_hud.w != w || g_hud.h != h) {
			[g_hud.tex release];
			MTLTextureDescriptor *td = [MTLTextureDescriptor
				texture2DDescriptorWithPixelFormat:
					MTLPixelFormatRGBA8Unorm
							     width:(NSUInteger)w
							    height:(NSUInteger)h
							 mipmapped:NO];
			g_hud.tex = [g_dev newTextureWithDescriptor:td];
			g_hud.w = w, g_hud.h = h;
			changed = 1;
		}
		if (changed)
			[g_hud.tex replaceRegion:MTLRegionMake2D(0, 0,
								 (NSUInteger)w,
								 (NSUInteger)h)
				     mipmapLevel:0
				       withBytes:rgba
				     bytesPerRow:(NSUInteger)w * 4];
		if (g_pending_clear)
			begin_pass();
		end_pass();

		float tw = (float)bb->tex.width, th = (float)bb->tex.height;
		int px = 16, py = 16, ps = 2;
		if (place)
			place((int)tw, (int)th, w, h, &px, &py, &ps);
		float r[4] = { -1.0f + px / tw * 2.0f, 1.0f - py / th * 2.0f,
			       w * ps / tw * 2.0f, h * ps / th * 2.0f };
		MTLRenderPassDescriptor *rp =
			[MTLRenderPassDescriptor renderPassDescriptor];
		rp.colorAttachments[0].texture = bb->tex;
		rp.colorAttachments[0].loadAction = MTLLoadActionLoad;
		rp.colorAttachments[0].storeAction = MTLStoreActionStore;
		id<MTLRenderCommandEncoder> e =
			[cmd() renderCommandEncoderWithDescriptor:rp];
		[e setViewport:(MTLViewport){ 0, 0, tw, th, 0, 1 }];
		[e setRenderPipelineState:g_hud.pipe];
		[e setVertexBytes:r length:sizeof r atIndex:0];
		[e setFragmentTexture:g_hud.tex atIndex:0];
		[e drawPrimitives:MTLPrimitiveTypeTriangleStrip
			vertexStart:0
			vertexCount:4];
		[e endEncoding];
		g_targets_changed = 1;
	}
}
