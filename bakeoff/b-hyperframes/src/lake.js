/*
 * lake-drop renderer (candidate B). Pure CPU, double-precision JS: every frame is a pure function
 * of the frame number n. The wave simulation is re-run from t = 0 (or from a cached checkpoint)
 * whenever a frame earlier than the current simulation step is requested, so seeks in any
 * order, or in parallel workers, give identical bytes.
 * Output of render(n) is a 270x480 palette-index buffer; blit() expands it x4 (nearest) to RGBA.
 * Algorithms follow bakeoff/scene/SEMANTICS.md; artistic choices are listed in NOTES.md.
 */
(function (G) {
  'use strict';
  const TAU = Math.PI * 2;

  function mulberry32(seed) {
    let a = seed >>> 0;
    return function () {
      a = (a + 0x6d2b79f5) | 0;
      let t = Math.imul(a ^ (a >>> 15), 1 | a);
      t ^= t + Math.imul(t ^ (t >>> 7), 61 | t);
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
  }

  const hexRGB = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
  const s2l = (c) => { c /= 255; return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4); };
  const hexLin = (h) => hexRGB(h).map(s2l);
  const lerp = (a, b, t) => a + (b - a) * t;
  const BAYER4 = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

  function oklab(r, g, b, out, o) {
    const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
    const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
    const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
    out[o] = 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s;
    out[o + 1] = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
    out[o + 2] = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
  }

  function create(scene) {
    const cv = scene.canvas;
    const W = cv.internal_w, H = cv.internal_h, SC = cv.scale;
    const OW = W * SC, OH = H * SC;

    // ---- palette ----
    const NP = scene.palette.length;
    const palRGB = scene.palette.map(hexRGB);
    const palLin = scene.palette.map(hexLin);
    const palLab = new Float64Array(NP * 3);
    palLin.forEach((c, i) => oklab(c[0], c[1], c[2], palLab, i * 3));
    const palIdx = {};
    scene.palette.forEach((h, i) => { palIdx[h.toLowerCase()] = i; });
    const pal32 = new Uint32Array(NP);
    palRGB.forEach((c, i) => { pal32[i] = (255 << 24) | (c[2] << 16) | (c[1] << 8) | c[0]; });
    const lab = new Float64Array(3);
    const cl = (v) => (v < 0 ? 0 : v > 1 ? 1 : v);

    function nearest(r, g, b) {
      oklab(cl(r), cl(g), cl(b), lab, 0);
      let best = 0, bd = Infinity;
      for (let i = 0; i < NP; i++) {
        const dL = lab[0] - palLab[i * 3], da = lab[1] - palLab[i * 3 + 1], db = lab[2] - palLab[i * 3 + 2];
        const d = dL * dL + da * da + db * db;
        if (d < bd) { bd = d; best = i; }
      }
      return best;
    }
    function dither(r, g, b, bay) {
      oklab(cl(r), cl(g), cl(b), lab, 0);
      let a = 0, c = 0, d1 = Infinity, d2 = Infinity;
      for (let i = 0; i < NP; i++) {
        const dL = lab[0] - palLab[i * 3], da = lab[1] - palLab[i * 3 + 1], db = lab[2] - palLab[i * 3 + 2];
        const d = dL * dL + da * da + db * db;
        if (d < d1) { d2 = d1; c = a; d1 = d; a = i; } else if (d < d2) { d2 = d; c = i; }
      }
      const ax = palLab[a * 3], ay = palLab[a * 3 + 1], az = palLab[a * 3 + 2];
      const ex = palLab[c * 3] - ax, ey = palLab[c * 3 + 1] - ay, ez = palLab[c * 3 + 2] - az;
      const t = ((lab[0] - ax) * ex + (lab[1] - ay) * ey + (lab[2] - az) * ez) / (ex * ex + ey * ey + ez * ez);
      return t + bay * 0.5 > 0.5 ? c : a;
    }

    // ---- static scene data (RNG order: stars, then treeline with its own seed) ----
    const SKY = scene.sky, SY1 = SKY.y1;
    const rng = mulberry32(scene.seed);
    const stars = [];
    for (let i = 0; i < scene.stars.count; i++) {
      const x = Math.floor(rng() * 270), y = Math.floor(rng() * 230);
      const f = lerp(scene.stars.twinkle_hz_range[0], scene.stars.twinkle_hz_range[1], rng());
      const ph = rng() * TAU;
      stars.push({ x, y, f, ph });
    }
    const starLin = hexLin('#e8ecf5');
    const TL = scene.treeline;
    const trng = mulberry32(TL.height_profile_seed);
    const treeH = [];
    for (let x = 0; x < W; x += TL.segment_w) treeH.push(TL.min_h + Math.floor(trng() * (TL.max_h - TL.min_h + 1)));
    const treeIdx = palIdx[TL.color.toLowerCase()], treeLin = hexLin(TL.color);

    // sky gradient (linear RGB) + moon halo; kind: 0 sky, 1 tree, 2 moon disc
    const baseSky = new Float32Array(W * SY1 * 3); // gradient + halo (sky layer)
    const reflLin = new Float32Array(W * SY1 * 3); // gradient + treeline only (what the lake mirrors)
    const kind = new Uint8Array(W * SY1);
    const stops = SKY.gradient.map((s) => ({ y: s.y, c: hexLin(s.color) }));
    const MN = scene.moon, haloLin = hexLin(MN.halo_color);
    for (let y = 0; y < SY1; y++) {
      const py = y + 0.5;
      let c;
      if (py <= stops[0].y) c = stops[0].c;
      else if (py >= stops[stops.length - 1].y) c = stops[stops.length - 1].c;
      else {
        let k = 0;
        while (py > stops[k + 1].y) k++;
        const u = (py - stops[k].y) / (stops[k + 1].y - stops[k].y);
        c = [0, 1, 2].map((q) => lerp(stops[k].c[q], stops[k + 1].c[q], u));
      }
      for (let x = 0; x < W; x++) {
        const d = Math.hypot(x + 0.5 - MN.x, py - MN.y);
        const h = d < MN.halo_r ? MN.halo_strength * Math.pow(1 - d / MN.halo_r, 2) : 0;
        const o = (y * W + x) * 3;
        reflLin[o] = c[0]; reflLin[o + 1] = c[1]; reflLin[o + 2] = c[2];
        baseSky[o] = c[0] + haloLin[0] * h;
        baseSky[o + 1] = c[1] + haloLin[1] * h;
        baseSky[o + 2] = c[2] + haloLin[2] * h;
        if (d <= MN.r) kind[y * W + x] = 2;
      }
    }
    const moonIdx = palIdx[MN.color.toLowerCase()], moonLin = hexLin(MN.color);
    for (let x = 0; x < W; x++) {
      const h = treeH[Math.floor(x / TL.segment_w)];
      for (let y = TL.base_y - h; y < TL.base_y; y++) kind[y * W + x] = 1;
    }
    for (let i = 0; i < W * SY1; i++) if (kind[i] === 1) { const o = i * 3; reflLin[o] = treeLin[0]; reflLin[o + 1] = treeLin[1]; reflLin[o + 2] = treeLin[2]; }
    const skyLin = new Float32Array(baseSky.length); // per-frame sky layer

    // ---- lake / sim parameters ----
    const LK = scene.lake, LY0 = LK.y0, LY1 = LK.y1, LH = LY1 - LY0;
    const SIM = LK.sim, GS = SIM.grid_scale;
    const GW = W * GS, GH = LH * GS, PW = GW + 2, PH = GH + 2;
    const DT = 1 / 240, SUB = 4, C2 = SIM.wave_speed_px_s * SIM.wave_speed_px_s;
    const INVH2 = GS * GS;
    const squash = (y) => lerp(SIM.squash_far, SIM.squash_near, (y - LY0) / LH);
    const rowS2 = new Float64Array(GH);
    for (let j = 0; j < GH; j++) { const s = squash(LY0 + (j + 0.5) / GS); rowS2[j] = s * s; }
    // damping: global + sponge near the (reflective) boundary
    const damp = new Float64Array(GW * GH);
    const SPONGE = 6;
    for (let j = 0; j < GH; j++) for (let i = 0; i < GW; i++) {
      const e = Math.min(i, GW - 1 - i, j, GH - 1 - j);
      const u = e < SPONGE ? 1 - e / SPONGE : 0;
      damp[j * GW + i] = SIM.damping_per_s + 14 * u * u;
    }
    const drops = LK.drops;
    const impactStep = drops.map((d) => Math.round(d.t_impact * 240));

    let Hc = new Float32Array(PW * PH), Ho = new Float32Array(PW * PH), Hn = new Float32Array(PW * PH);
    let kcur = 0;
    const ckpt = new Map(); // step -> [H, Ho]
    ckpt.set(0, [Hc.slice(), Ho.slice()]);
    const CK_EVERY = 60;

    function ghost(A) {
      for (let j = 1; j <= GH; j++) { A[j * PW] = A[j * PW + 1]; A[j * PW + GW + 1] = A[j * PW + GW]; }
      for (let i = 0; i < PW; i++) { A[i] = A[PW + i]; A[(GH + 1) * PW + i] = A[GH * PW + i]; }
    }
    function addImpact(d) {
      for (let j = 0; j < GH; j++) {
        const y = LY0 + (j + 0.5) / GS, s = squash(y), dy = (y - d.y) / s;
        for (let i = 0; i < GW; i++) {
          const dx = (i + 0.5) / GS - d.x;
          const v = -d.strength * Math.exp(-(dx * dx + dy * dy) / (d.radius_px * d.radius_px));
          const o = (j + 1) * PW + i + 1;
          Hc[o] += v; Ho[o] += v;
        }
      }
    }
    function step() {
      ghost(Hc);
      const dt2 = DT * DT * C2 * INVH2;
      for (let j = 0; j < GH; j++) {
        const s2 = rowS2[j];
        let o = (j + 1) * PW + 1;
        let di = j * GW;
        for (let i = 0; i < GW; i++, o++, di++) {
          const c = Hc[o];
          const lap = Hc[o - 1] + Hc[o + 1] - 2 * c + s2 * (Hc[o - PW] + Hc[o + PW] - 2 * c);
          Hn[o] = 2 * c - Ho[o] + dt2 * lap - 2 * damp[di] * DT * (c - Ho[o]);
        }
      }
      const t = Ho; Ho = Hc; Hc = Hn; Hn = t;
      kcur++;
      for (let d = 0; d < drops.length; d++) if (kcur === impactStep[d]) addImpact(drops[d]);
      if (kcur % CK_EVERY === 0 && !ckpt.has(kcur)) ckpt.set(kcur, [Hc.slice(), Ho.slice()]);
    }
    function simTo(n) {
      const target = n * SUB;
      if (target < kcur) {
        let k = Math.floor(target / CK_EVERY) * CK_EVERY;
        while (!ckpt.has(k)) k -= CK_EVERY;
        Hc.set(ckpt.get(k)[0]); Ho.set(ckpt.get(k)[1]); kcur = k;
      }
      while (kcur < target) step();
    }
    function Hs(px, py) { // bilinear H at pixel-space point
      let gx = px * GS - 0.5, gy = (py - LY0) * GS - 0.5;
      gx = gx < 0 ? 0 : gx > GW - 1 ? GW - 1 : gx;
      gy = gy < 0 ? 0 : gy > GH - 1 ? GH - 1 : gy;
      const i = Math.min(Math.floor(gx), GW - 2), j = Math.min(Math.floor(gy), GH - 2);
      const fx = gx - i, fy = gy - j, o = (j + 1) * PW + i + 1;
      return lerp(lerp(Hc[o], Hc[o + 1], fx), lerp(Hc[o + PW], Hc[o + PW + 1], fx), fy);
    }

    // ---- lights ----
    const LT = scene.lantern, LL = LT.light, lanLin = hexLin(LL.color);
    const lanW = LT.body.w, lanH = LT.body.h;
    const lanX0 = LT.x - lanW / 2, lanY0 = LT.y - lanH;
    const glassX0 = LT.x - 1, glassY0 = LT.y - 6; // 2x3 emissive glass
    const gcx = glassX0 + 1, gcy = glassY0 + 1.5; // glass centre
    const lanBody = palIdx[LT.body.color.toLowerCase()], lanGlass = palIdx[LT.body.glass_color.toLowerCase()];
    const intensity = (t) => {
      let s = 0;
      for (const f of LL.flicker) s += f.amp * Math.sin(TAU * f.hz * t + f.phase);
      return LL.intensity * (1 + s);
    };
    const ML = scene.moonlight, mdl = Math.hypot(...ML.dir);
    const mdir = ML.dir.map((v) => v / mdl);
    const mlLin = hexLin(ML.color).map((v) => v * ML.strength);
    const hv = [mdir[0], mdir[1], mdir[2] + 1], hl = Math.hypot(...hv);
    const moonH = hv.map((v) => v / hl); // half vector for view = (0,0,1)
    const glintLin = hexLin(MN.halo_color);
    const ambLin = hexLin(scene.ambient.color).map((v) => v * scene.ambient.strength);

    // ---- static dock + posts ----
    const DK = scene.dock, PL = DK.planks;
    const dockIdx = new Int16Array(W * H).fill(-1); // albedo palette index of dock pixels
    const occStatic = new Uint8Array(W * H);
    for (const p of DK.posts) {
      for (let y = PL.y0; y < DK.post_bottom_y; y++) for (let x = p.x; x < p.x + p.w; x++) dockIdx[y * W + x] = palIdx[DK.post_color.toLowerCase()];
    }
    for (let y = PL.y0; y < PL.y1; y++) for (let x = PL.x0; x < PL.x1; x++) {
      const c = (x - PL.x0) % PL.gap_every_px === PL.gap_every_px - 1 ? PL.gap_color : y === PL.y0 ? PL.edge_color : PL.color;
      dockIdx[y * W + x] = palIdx[c.toLowerCase()];
    }
    for (const p of DK.posts) {
      for (let y = PL.y1; y < DK.post_bottom_y; y++) for (let x = p.x; x < p.x + p.w; x++) occStatic[y * W + x] = 1;
    }
    const occ = new Uint8Array(W * H);

    // ---- character ----
    const CH = scene.character, GRID = CH.grid, GRH = GRID.length;
    const chY0 = CH.anchor.y - GRH;

    function occluded(px, py) {
      const sx = px + 0.5, sy = py + 0.5, dx = gcx - sx, dy = gcy - sy, dist = Math.hypot(dx, dy);
      const ux = dx / dist, uy = dy / dist, n = Math.floor(dist);
      for (let k = 1; k <= n; k++) {
        const ix = Math.floor(sx + ux * k), iy = Math.floor(sy + uy * k);
        if ((ix !== px || iy !== py) && occ[iy * W + ix]) return true;
      }
      return false;
    }

    const out = new Uint8Array(W * H);
    const col = [0, 0, 0];
    let I = 1;

    // lantern light colour at pixel (without shadow); returns scalar falloff*I
    function lanFall(px, py) {
      const d = Math.hypot(px + 0.5 - gcx, py + 0.5 - gcy);
      return d < LL.radius_px ? Math.pow(1 - d / LL.radius_px, 2) * I : 0;
    }
    function litFlat(x, y, alb, nz) {
      const ndl = Math.max(0, nz * mdir[2]);
      let lf = lanFall(x, y);
      if (lf > 0 && LT.casts_shadows && occluded(x, y)) lf *= 0.15;
      for (let q = 0; q < 3; q++) col[q] = alb[q] * (ambLin[q] + mlLin[q] * ndl + lanLin[q] * lf);
    }

    function render(n) {
      n = Math.round(n);
      const t = n / 60;
      simTo(n);
      I = intensity(t);

      // sky layer (reflection source)
      skyLin.set(baseSky);
      for (const s of stars) {
        const L = scene.stars.min_level + (1 - scene.stars.min_level) * (0.5 + 0.5 * Math.sin(TAU * s.f * t + s.ph));
        const o = (s.y * W + s.x) * 3;
        skyLin[o] += starLin[0] * L; skyLin[o + 1] += starLin[1] * L; skyLin[o + 2] += starLin[2] * L;
      }
      for (let i = 0; i < W * SY1; i++) if (kind[i] === 1) { const o = i * 3; skyLin[o] = treeLin[0]; skyLin[o + 1] = treeLin[1]; skyLin[o + 2] = treeLin[2]; }

      // character pixels (breath) and occluders
      occ.set(occStatic);
      const chPix = [];
      const sh = CH.breath.rows_affected, shift = Math.round(CH.breath.amplitude_px * (0.5 - 0.5 * Math.cos(TAU * t / CH.breath.period_s)));
      const place = (srcRow, dstRow) => {
        const line = GRID[srcRow];
        for (let c = 0; c < line.length; c++) {
          const key = line[c];
          const v = CH.legend[key];
          if (v == null) continue;
          chPix.push([CH.anchor.x + c, chY0 + dstRow, v]);
        }
      };
      for (let r = 0; r < GRH; r++) {
        if (r >= sh[0] && r <= sh[1]) place(r, r - shift); else place(r, r);
      }
      for (let k = 0; k < shift; k++) place(sh[1], sh[1] - k); // fill the hole under the lifted block
      for (const p of chPix) occ[p[1] * W + p[0]] = 1;

      // sky + treeline + moon
      for (let y = 0; y < SY1; y++) {
        for (let x = 0; x < W; x++) {
          const k = kind[y * W + x];
          if (k === 1) out[y * W + x] = treeIdx;
          else if (k === 2) out[y * W + x] = moonIdx;
          else {
            const o = (y * W + x) * 3;
            out[y * W + x] = dither(skyLin[o], skyLin[o + 1], skyLin[o + 2], BAYER4[(y & 3) * 4 + (x & 3)] / 16 - 0.5);
          }
        }
      }

      // lake
      const refl = LK.reflection;
      for (let y = LY0; y < LY1; y++) {
        const py = y + 0.5, depth = (py - LY0) / LH;
        const F = lerp(refl.fresnel_far, refl.fresnel_near, depth);
        const base = [0, 1, 2].map((q) => lerp(hexLinC.far[q], hexLinC.near[q], depth));
        for (let x = 0; x < W; x++) {
          const px = x + 0.5;
          const dHx = Hs(px + 0.5, py) - Hs(px - 0.5, py), dHy = Hs(px, py + 0.5) - Hs(px, py - 0.5);
          let nx = -dHx * SIM.normal_strength, ny = -dHy * SIM.normal_strength;
          const nl = Math.sqrt(nx * nx + ny * ny + 1);
          nx /= nl; ny /= nl; const nz = 1 / nl;
          // lighting
          const ndl = Math.max(0, nx * mdir[0] + ny * mdir[1] + nz * mdir[2]);
          let lf = lanFall(x, y), shad = 1;
          if (lf > 0 && LT.casts_shadows && occluded(x, y)) shad = 0.15;
          const lit = [0, 1, 2].map((q) => base[q] * (ambLin[q] + mlLin[q] * ndl + lanLin[q] * lf * shad));
          // sky reflection (mirrored y, ripple-distorted)
          let ry = Math.floor(2 * LY0 - py + ny * 4), rx = Math.floor(px + nx * 3);
          ry = ry < 0 ? 0 : ry >= SY1 ? SY1 - 1 : ry; rx = rx < 0 ? 0 : rx >= W ? W - 1 : rx;
          const ro = (ry * W + rx) * 3;
          let r = lit[0] * (1 - F) + reflLin[ro] * F, g = lit[1] * (1 - F) + reflLin[ro + 1] * F, b = lit[2] * (1 - F) + reflLin[ro + 2] * F;
          // lantern water sheen (artistic): the lantern glow catches the water, sparkles on slopes
          if (lf > 0) {
            const dl = Math.hypot(gcx - px, gcy - py);
            const facing = (nx * (gcx - px) + ny * (gcy - py)) / dl; // slope tilted toward the lantern
            const sv = lf * shad * 0.55 * Math.min(1, Math.max(0, facing) * 6);
            r += lanLin[0] * sv; g += lanLin[1] * sv; b += lanLin[2] * sv;
          }
          // moon glints (artistic): Blinn-Phong style lobe, only slopes tilted toward the moon light
          {
            const sp = Math.min(1, Math.max(0, (nx * moonH[0] + ny * moonH[1] + nz * moonH[2] - 0.955) / 0.045));
            const crest = Math.min(1, Math.hypot(nx, ny) * 2.2); // ripple relief visible on every side
            const sv = sp * sp * (0.35 + F) + crest * crest * 0.22 * (0.5 + F);
            r += glintLin[0] * sv; g += glintLin[1] * sv; b += glintLin[2] * sv;
          }
          // reflection columns
          const hwM = refl.moon_column_halfwidth_px * (1 - depth);
          if (Math.abs(px - (MN.x + nx * refl.moon_column_distort_px)) <= hwM) {
            r += moonLin[0] * F * 0.9; g += moonLin[1] * F * 0.9; b += moonLin[2] * F * 0.9;
          }
          if (y >= LT.y) {
            const hwL = refl.lantern_column_halfwidth_px * (1 - depth);
            if (Math.abs(px - (LT.x + nx * refl.lantern_column_distort_px)) <= hwL) {
              const k = I * F * 0.9;
              r += lanLin[0] * k; g += lanLin[1] * k; b += lanLin[2] * k;
            }
          }
          out[y * W + x] = nearest(r, g, b);
        }
      }

      // falling drops + splash particles
      for (let di = 0; di < drops.length; di++) {
        const d = drops[di], ti = d.t_impact, dc = palIdx[LK.drop_color.toLowerCase()];
        if (t >= ti - d.fall_time_s && t < ti) {
          const u = (t - (ti - d.fall_time_s)) / d.fall_time_s;
          const yy = Math.floor(d.fall_from_y + (d.y - d.fall_from_y) * u * u);
          for (let q = 0; q < 2; q++) if (yy + q >= 0 && yy + q < H) out[(yy + q) * W + d.x] = dc;
        }
        const tau = t - ti, sp = LK.splash;
        if (tau >= 0 && tau < sp.life_s) {
          const pr = mulberry32(scene.seed + di + 1), sc = palIdx[sp.color.toLowerCase()];
          for (let i = 0; i < sp.particles; i++) {
            const ang = Math.PI * (i + 1) / (sp.particles + 1), v = lerp(sp.speed_px_s[0], sp.speed_px_s[1], pr());
            const x = d.x + Math.cos(ang) * v * tau, y = d.y - Math.sin(ang) * v * tau + 0.5 * sp.gravity_px_s2 * tau * tau;
            if (tau > 0 && y > d.y) continue;
            const ix = Math.floor(x), iy = Math.floor(y);
            if (ix >= 0 && ix < W && iy >= 0 && iy < H) out[iy * W + ix] = sc;
          }
        }
      }

      // dock + posts
      for (let y = PL.y0; y < DK.post_bottom_y; y++) for (let x = 0; x < W; x++) {
        const pi = dockIdx[y * W + x];
        if (pi < 0) continue;
        litFlat(x, y, palLin[pi], 1);
        out[y * W + x] = nearest(col[0], col[1], col[2]);
      }

      // lantern body (lit) and glass (emissive)
      for (let y = lanY0; y < lanY0 + lanH; y++) for (let x = lanX0; x < lanX0 + lanW; x++) {
        if (x >= glassX0 && x < glassX0 + 2 && y >= glassY0 && y < glassY0 + 3) { out[y * W + x] = lanGlass; continue; }
        litFlat(x, y, palLin[lanBody], 1);
        out[y * W + x] = nearest(col[0], col[1], col[2]);
      }

      // character
      for (const p of chPix) {
        litFlat(p[0], p[1], palLin[p[2]], 1);
        out[p[1] * W + p[0]] = nearest(col[0], col[1], col[2]);
      }
      return out;
    }
    const hexLinC = { far: hexLin(LK.color_far), near: hexLin(LK.color_near) };

    // expand to OWxOH RGBA (x4 nearest, no smoothing)
    function blit(idxBuf, u32) {
      for (let y = 0; y < H; y++) {
        const r0 = y * SC * OW;
        for (let x = 0; x < W; x++) {
          const v = pal32[idxBuf[y * W + x]], o = r0 + x * SC;
          for (let k = 0; k < SC; k++) u32[o + k] = v;
        }
        for (let k = 1; k < SC; k++) u32.copyWithin(r0 + k * OW, r0, r0 + OW);
      }
    }
    return { W, H, OW, OH, render, blit, palette: palRGB, pal32 };
  }

  G.LakeDrop = { create, mulberry32 };
})(typeof window !== 'undefined' ? window : globalThis);
