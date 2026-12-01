// The background art drawn with WebGL: the valley plate and the cliff drift side to side at
// different depths, and painted cloud banks pass at three depths behind the cliff. Without
// WebGL, or with reduced motion, the CSS layers in #scene stay.
(function scene() {
  const host = document.getElementById('scene');
  if (!host || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  const canvas = document.createElement('canvas');
  canvas.className = 'scene-gl';
  const gl = canvas.getContext('webgl', { premultipliedAlpha: false, antialias: false });
  if (!gl) return;

  const VERT = `
    attribute vec2 p;
    void main() { gl_Position = vec4(p, 0.0, 1.0); }`;

  const FRAG = `
    precision mediump float;
    uniform sampler2D plate, cliff, clouds;
    uniform vec2 res, img, cloudImg;
    uniform float t;

    // One cloud bank (the clouds image) repeating sideways with gaps. h: its height as a share
    // of the window; y: its centre, from the top; x0: where its left end starts, as a share of
    // the width; speed: screen pixels a second at 576 high, negative moving left. flip mirrors
    // it so the layers don't look alike.
    vec4 bank(vec2 frag, float h, float y, float x0, float speed, float flip) {
      float hp = h * res.y, wp = hp * cloudImg.x / cloudImg.y;
      float x = mod(frag.x - (x0 * res.x + t * speed * res.y / 576.0), wp * 1.6);
      if (x > wp) return vec4(0.0);
      float u = x / wp;
      float v = (res.y * (1.0 - y) + 0.5 * hp - frag.y) / hp;
      if (v < 0.0 || v > 1.0) return vec4(0.0);
      return texture2D(clouds, vec2(mix(u, 1.0 - u, flip), v)); // premultiplied
    }

    // Screen position to image uv: the art covers the window with 8% to spare for the drift.
    vec2 toUv(vec2 frag, float driftPx) {
      float s = max(res.x / img.x, res.y / img.y) * 1.08;
      vec2 c = frag - 0.5 * res - vec2(driftPx, 0.0);
      vec2 uv = c / (img * s) + 0.5;
      return vec2(uv.x, 1.0 - uv.y);
    }

    void main() {
      vec2 frag = gl_FragCoord.xy;
      float sway = sin(t * 6.2832 / 72.0);

      // The plate, still, its sky a little paler so the moving clouds sit in front of it.
      vec2 puv = toUv(frag, sway * 6.0);
      vec3 paper = vec3(0.95, 0.93, 0.88);
      vec3 col = texture2D(plate, puv).rgb;
      col = mix(col, paper, 0.25 * smoothstep(0.5, 0.3, puv.y));

      // Painted cloud banks, back to front, each solid so it covers what is behind it:
      // far ones small, pale and slow; low ones out from behind the cliff, drifting left over
      // the mountains; near ones big and quicker.
      vec4 far = bank(frag, 0.20, 0.16, 0.30, 6.0, 1.0) * 0.8;
      col = col * (1.0 - far.a) + mix(far.rgb, paper * far.a, 0.35);
      vec4 low = bank(frag, 0.26, 0.47, 0.62, -9.0, 1.0) * 0.9;
      col = col * (1.0 - low.a) + mix(low.rgb, paper * low.a, 0.15);
      vec4 near = bank(frag, 0.40, 0.24, -0.35, 15.0, 0.0);
      col = col * (1.0 - near.a) + near.rgb;

      // The cliff and its party, drifting further than the plate.
      vec2 cuv = toUv(frag, sway * 22.0);
      vec4 fg = texture2D(cliff, cuv);
      col = mix(col, fg.rgb, fg.a);

      // The wash toward white that keeps text readable, lightest at the far right.
      float x = frag.x / res.x;
      float wash = x < 0.55 ? mix(0.60, 0.56, x / 0.55)
                 : x < 0.72 ? mix(0.56, 0.43, (x - 0.55) / 0.17)
                 : mix(0.43, 0.35, (x - 0.72) / 0.28);
      col = mix(col, vec3(1.0), wash);

      gl_FragColor = vec4(col, 1.0);
    }`;

  function shader(type, src) {
    const s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s));
    return s;
  }
  let prog;
  try {
    prog = gl.createProgram();
    gl.attachShader(prog, shader(gl.VERTEX_SHADER, VERT));
    gl.attachShader(prog, shader(gl.FRAGMENT_SHADER, FRAG));
    gl.linkProgram(prog);
    if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(prog));
  } catch (e) {
    console.warn('scene: WebGL shader failed, keeping the CSS layers', e);
    return;
  }
  gl.useProgram(prog);

  const buf = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  const loc = gl.getAttribLocation(prog, 'p');
  gl.enableVertexAttribArray(loc);
  gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);

  const u = (n) => gl.getUniformLocation(prog, n);
  const load = (src, unit, premultiply = false) => new Promise((resolve, reject) => {
    const im = new Image();
    im.onload = () => {
      const tex = gl.createTexture();
      gl.activeTexture(gl.TEXTURE0 + unit);
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, premultiply);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, im);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      resolve(im);
    };
    im.onerror = reject;
    im.src = src;
  });

  Promise.all([
    load('assets/scene-plate.webp', 0),
    load('assets/scene-cliff.webp', 1),
    load('assets/scene-clouds.webp', 2, true),
  ]).then(([im, , cl]) => {
    gl.uniform1i(u('plate'), 0);
    gl.uniform1i(u('cliff'), 1);
    gl.uniform1i(u('clouds'), 2);
    gl.uniform2f(u('img'), im.naturalWidth, im.naturalHeight);
    gl.uniform2f(u('cloudImg'), cl.naturalWidth, cl.naturalHeight);
    host.prepend(canvas);
    host.classList.add('gl');
    const start = performance.now();
    function frame() {
      const now = performance.now();
      const dpr = Math.min(devicePixelRatio || 1, 1.5);
      const w = Math.round(innerWidth * dpr), h = Math.round(innerHeight * dpr);
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
        gl.viewport(0, 0, w, h);
      }
      gl.uniform2f(u('res'), w, h);
      gl.uniform1f(u('t'), (now - start) / 1000);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      requestAnimationFrame(frame);
    }
    requestAnimationFrame(frame);
  }, (e) => console.warn('scene: art failed to load, keeping the CSS layers', e));
})();
