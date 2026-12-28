// SurfaceFlinger composites premultiplied pixels. Both paths output opaque RGB.
#ifdef EXTERNAL_TEXTURE
#extension GL_OES_EGL_image_external : require
precision mediump float;
uniform samplerExternalOES uTex;
vec3 sample_rgb(vec2 uv) {
  return texture2D(uTex, uv).rgb;
}
#else
precision mediump float;
uniform sampler2D uTex;
uniform int uSwizzle;
vec3 sample_rgb(vec2 uv) {
  vec4 c = texture2D(uTex, uv);
  return (uSwizzle == 1 || uSwizzle == 3) ? c.bgr : c.rgb;
}
#endif

uniform int uUpscaleMode;
uniform float uSharpen;
uniform vec2 uTexelSize;
uniform vec2 uSrcSize;
varying vec2 vUv;

float fsr_luma(vec3 c){ return dot(c, vec3(0.299, 0.587, 0.114)); }
float fsr_weight(vec2 pp, vec2 off, vec2 dir, vec2 stretch, float lob){
  vec2 d = off - pp;
  vec2 rot = vec2(d.x * dir.x + d.y * dir.y, d.x * (-dir.y) + d.y * dir.x) * stretch;
  float clp = 1.0 / max(lob, 0.25);
  float d2 = min(dot(rot, rot), clp);
  float w_b = 0.4 * d2 - 1.0;
  float w_a = lob * d2 - 1.0;
  return (1.5625 * w_b * w_b - 0.5625) * (w_a * w_a);
}
vec3 fsr_easu(vec2 uv){
  vec2 p = uv * uSrcSize - 0.5;
  vec2 fp = floor(p);
  vec2 pp = p - fp;
  vec2 base_uv = (fp + 0.5) * uTexelSize;
  vec3 f0 = sample_rgb(base_uv);
  vec3 g  = sample_rgb(base_uv + vec2(uTexelSize.x, 0.0));
  vec3 j  = sample_rgb(base_uv + vec2(0.0, uTexelSize.y));
  vec3 k  = sample_rgb(base_uv + uTexelSize);
  vec3 b  = sample_rgb(base_uv + vec2(0.0, -uTexelSize.y));
  vec3 c  = sample_rgb(base_uv + vec2(uTexelSize.x, -uTexelSize.y));
  vec3 e  = sample_rgb(base_uv + vec2(-uTexelSize.x, 0.0));
  vec3 h  = sample_rgb(base_uv + vec2(2.0 * uTexelSize.x, 0.0));
  vec3 i  = sample_rgb(base_uv + vec2(-uTexelSize.x, uTexelSize.y));
  vec3 l  = sample_rgb(base_uv + vec2(2.0 * uTexelSize.x, uTexelSize.y));
  vec3 n  = sample_rgb(base_uv + vec2(0.0, 2.0 * uTexelSize.y));
  vec3 o  = sample_rgb(base_uv + vec2(uTexelSize.x, 2.0 * uTexelSize.y));
  float lb = fsr_luma(b); float lc = fsr_luma(c); float le = fsr_luma(e); float lf = fsr_luma(f0);
  float lg = fsr_luma(g); float lh = fsr_luma(h); float li = fsr_luma(i); float lj = fsr_luma(j);
  float lk = fsr_luma(k); float ll = fsr_luma(l); float ln = fsr_luma(n); float lo = fsr_luma(o);
  vec2 g0 = vec2(lg - le, lj - lb);
  vec2 g1 = vec2(lh - lf, lk - lc);
  vec2 g2 = vec2(lk - li, ln - lf);
  vec2 g3 = vec2(ll - lj, lo - lg);
  vec2 w4 = vec2((1.0 - pp.x) * (1.0 - pp.y), pp.x * (1.0 - pp.y));
  vec2 w4b = vec2((1.0 - pp.x) * pp.y, pp.x * pp.y);
  vec2 dir = g0 * w4.x + g1 * w4.y + g2 * w4b.x + g3 * w4b.y;
  float dlen2 = dot(dir, dir);
  dir = (dlen2 > 1e-4) ? (dir * inversesqrt(dlen2)) : vec2(1.0, 0.0);
  float aniso = clamp(sqrt(dlen2) * 2.0, 0.0, 1.0);
  vec2 stretch = vec2(1.0 + aniso, 1.0 / (1.0 + aniso));
  float lob = mix(0.5, 0.25, aniso);
  vec3 acc = vec3(0.0); float wsum = 0.0; float w;
  w = fsr_weight(pp, vec2(0.0, -1.0), dir, stretch, lob); acc += b * w; wsum += w;
  w = fsr_weight(pp, vec2(1.0, -1.0), dir, stretch, lob); acc += c * w; wsum += w;
  w = fsr_weight(pp, vec2(-1.0, 0.0), dir, stretch, lob); acc += e * w; wsum += w;
  w = fsr_weight(pp, vec2(0.0, 0.0), dir, stretch, lob); acc += f0 * w; wsum += w;
  w = fsr_weight(pp, vec2(1.0, 0.0), dir, stretch, lob); acc += g * w; wsum += w;
  w = fsr_weight(pp, vec2(2.0, 0.0), dir, stretch, lob); acc += h * w; wsum += w;
  w = fsr_weight(pp, vec2(-1.0, 1.0), dir, stretch, lob); acc += i * w; wsum += w;
  w = fsr_weight(pp, vec2(0.0, 1.0), dir, stretch, lob); acc += j * w; wsum += w;
  w = fsr_weight(pp, vec2(1.0, 1.0), dir, stretch, lob); acc += k * w; wsum += w;
  w = fsr_weight(pp, vec2(2.0, 1.0), dir, stretch, lob); acc += l * w; wsum += w;
  w = fsr_weight(pp, vec2(0.0, 2.0), dir, stretch, lob); acc += n * w; wsum += w;
  w = fsr_weight(pp, vec2(1.0, 2.0), dir, stretch, lob); acc += o * w; wsum += w;
  vec3 mn4 = min(min(f0, g), min(j, k));
  vec3 mx4 = max(max(f0, g), max(j, k));
  return clamp(acc / max(wsum, 0.0001), mn4, mx4);
}
void main(){
  vec3 e = (uUpscaleMode == 2) ? fsr_easu(vUv) : sample_rgb(vUv);
  if (uSharpen <= 0.001) { gl_FragColor = vec4(e, 1.0); return; }
  vec3 b = sample_rgb(vUv + vec2(0.0, -uTexelSize.y));
  vec3 d = sample_rgb(vUv + vec2(-uTexelSize.x, 0.0));
  vec3 f = sample_rgb(vUv + vec2(uTexelSize.x, 0.0));
  vec3 h = sample_rgb(vUv + vec2(0.0, uTexelSize.y));
  vec3 mn = min(min(min(b, d), min(f, h)), e);
  vec3 mx = max(max(max(b, d), max(f, h)), e);
  vec3 amp = clamp(min(mn, 1.0 - mx) / max(mx, vec3(0.0001)), 0.0, 1.0);
  vec3 w = -sqrt(amp) * mix(0.125, 0.20, uSharpen);
  vec3 out_rgb = clamp((e + (b + d + f + h) * w) / (1.0 + 4.0 * w), 0.0, 1.0);
  gl_FragColor = vec4(out_rgb, 1.0);
}
