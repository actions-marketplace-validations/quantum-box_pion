// The map's perspective camera projects galaxies, gas and file stars together.
// These coordinates are relative to the centre of the workspace, in scene units.
interface Galaxy extends Point3 {
  crate: number;
  radius: number;
}
type GalaxyLink = [from: number, to: number, count: number];

function layOutGalaxies(crates: number[], links: GalaxyLink[], focal: number) {
  const index = new Map(crates.map((crate, i) => [crate, i]));
  const sizes = crates.map((crate) => 8 + 3.2 * Math.sqrt(workspaceFileGraph.crateFiles[crate].length));
  const spread = Math.sqrt(sizes.reduce((total, size) => total + (size + 10) ** 2, 0));
  const balance = crates.map(() => ({ out: 0, incoming: 0 }));
  const pairs = links.map(([from, to, count]) => {
    const i = index.get(from)!;
    const j = index.get(to)!;
    balance[i].out += count;
    balance[j].incoming += count;
    return { i, j, count };
  });
  const most = Math.max(1, ...links.map(([, , count]) => count));
  const golden = Math.PI * (3 - Math.sqrt(5));
  const points = crates.map((crate, i) => {
    const { out, incoming } = balance[i];
    const level = (out - incoming) / (out + incoming + 1);
    const reach = Math.sqrt((i + 1) / crates.length) * spread;
    // Separate equally connected crates along the line of sight as well.
    const depth = (i === 0 ? 0.44 : galaxyRandom(crate)() * 2 - 1) * spread;
    return { x: Math.cos(i * golden) * reach, y: Math.sin(i * golden) * reach, z: depth, depth, level };
  });
  // A spring for each dependency and a soft vertical constraint for its direction.
  // Use the full spatial distance, including the depth of the two endpoints.
  for (let step = 0; step < 180; step++) {
    const moves = points.map(() => ({ x: 0, y: 0, z: 0 }));
    function move(i: number, j: number, weight: number) {
      const dx = (points[i].x - points[j].x) * weight;
      const dy = (points[i].y - points[j].y) * weight;
      const dz = (points[i].z - points[j].z) * weight;
      moves[i].x += dx; moves[j].x -= dx;
      moves[i].y += dy; moves[j].y -= dy;
      moves[i].z += dz; moves[j].z -= dz;
    }
    for (let i = 0; i < points.length; i++) {
      const p = points[i];
      for (let j = i + 1; j < points.length; j++) {
        const q = points[j];
        const squared = Math.max(1, (p.x - q.x) ** 2 + (p.y - q.y) ** 2 + (p.z - q.z) ** 2);
        move(i, j, (sizes[i] + sizes[j] + 24) ** 2 / (squared * Math.sqrt(squared)));
      }
    }
    for (const { i, j, count } of pairs) move(i, j, -0.006 * (0.3 + Math.sqrt(count / most)));
    points.forEach((p, i) => {
      const x = moves[i].x - p.x * 0.012;
      const y = moves[i].y + (p.level * spread * 0.85 - p.y) * 0.018;
      const z = moves[i].z + (p.depth - p.z) * 0.04;
      const amount = Math.min(1, (12 - step * 0.064) / Math.max(0.001, Math.hypot(x, y, z)));
      p.x += x * amount;
      p.y += y * amount;
      p.z += z * amount;
    });
  }

  // Resolve overlaps once at the home angle, then unproject the centres.
  // Turning the camera afterwards never rearranges a crate or flattens its orbit.
  const zSpan = Math.max(1, ...points.map((p) => Math.abs(p.z)));
  const depths = points.map((p) => points.length === 1 ? 0 : (p.z / zSpan) * 1.65);
  const magnification = depths.map((z) => focal / (focal - z));
  const front = points.map((p, i) => ({
    x: p.x * magnification[i],
    y: p.y * magnification[i],
  }));
  const radii = sizes.map((size, i) => size * magnification[i]);
  separate(front, radii, 15);
  return { crates, sizes, depths, magnification, radii, front };
}

// Spread the centres across wide or tall editors. Never stretch a disc or
// re-run the simulation when the explorer or the problems panel resizes.
function frameGalaxies(layout: ReturnType<typeof layOutGalaxies>, aspect: number): Galaxy[] {
  const { crates, sizes, depths, magnification, radii } = layout;
  const front = layout.front.map(({ x, y }) => ({ x, y }));
  const width = Math.min(1.64, Math.max(1, aspect));
  const height = Math.min(1.64, Math.max(1, 1 / aspect));
  if (crates.length > 3) {
    const xs = front.map((p) => p.x);
    const ys = front.map((p) => p.y);
    const dx = Math.max(...xs) - Math.min(...xs);
    const dy = Math.max(...ys) - Math.min(...ys);
    const ratio = (width * Math.max(1, dy)) / (height * Math.max(1, dx));
    for (const point of front) {
      point.x *= Math.min(2.3, Math.max(1, ratio));
      point.y *= Math.min(2.3, Math.max(1, 1 / ratio));
    }
  }
  const left = Math.min(...front.map((p, i) => p.x - radii[i]));
  const right = Math.max(...front.map((p, i) => p.x + radii[i]));
  const top = Math.max(...front.map((p, i) => p.y + radii[i]));
  const bottom = Math.min(...front.map((p, i) => p.y - radii[i]));
  const scale = (crates.length === 1 ? 2.96 : 3.52) / Math.max((right - left) / width, (top - bottom) / height);
  return crates.map((crate, i) => ({
    crate,
    x: ((front[i].x - (left + right) / 2) * scale) / magnification[i],
    y: ((front[i].y - (top + bottom) / 2) * scale) / magnification[i],
    z: depths[i],
    radius: sizes[i] * scale,
  }));
}

// Mix the whole crate name. Consecutive integer seeds give nearly identical
// first samples, making the axes of neighbouring discs almost parallel.
function galaxyRandom(crate: number) {
  let hash = 2166136261;
  for (const c of nodes[crate].name) hash = Math.imul(hash ^ c.charCodeAt(0), 16777619);
  return seeded(hash >>> 0);
}

interface GalaxyCloud extends Point3 {
  size: number;
  opacity: number;
  brush: HTMLCanvasElement;
}
interface GalaxyStar extends Point3 {
  id: number;
  flux: number;
}

// The small textures are radial falloffs for individual parcels of gas, not
// images of the discs. Both the spiral and the bulge have a volume in XYZ.
function lightBrush(colour: string, core = false) {
  const tile = document.createElement("canvas");
  tile.width = tile.height = 64;
  const paint = required(tile.getContext("2d"), "light profile");
  const profile = paint.createRadialGradient(32, 32, 0, 32, 32, 32);
  profile.addColorStop(0, core ? "#fffdf5" : colour);
  profile.addColorStop(0.16, colour + (core ? "df" : "eb"));
  profile.addColorStop(0.42, colour + (core ? "3a" : "78"));
  profile.addColorStop(0.72, colour + "18");
  profile.addColorStop(1, colour + "00");
  paint.fillStyle = profile;
  paint.fillRect(0, 0, 64, 64);
  return tile;
}

function createGalaxyScene() {
  const blue = lightBrush("#6696fa");
  const violet = lightBrush("#8b79da");
  const amber = lightBrush("#ffb578");
  const dust = lightBrush("#120e25");
  const white = lightBrush("#ffe6b9", true);
  const cool = lightBrush("#9ecbff", true);
  const gas = [blue, violet, blue, lightBrush("#b9d7ff"), lightBrush("#ed9dbd")];

  function populate(g: Galaxy, primary: boolean, budget: number, focal: number) {
    const files = workspaceFileGraph.crateFiles[g.crate];
    const random = galaxyRandom(g.crate);
    const normal = () => (random() + random() + random() + random() - 2) * 1.73;
    random(); // The first sample determines distance in layOutGalaxies.
    const angle = primary ? -0.32 : random() * Math.PI;
    const tilt = primary ? 1.3 : (0.33 + random() * 1.1) * (random() > 0.5 ? 1 : -1);
    const [cos, sin] = [Math.cos(angle), Math.sin(angle)];
    const [rise, run] = [Math.sin(tilt), Math.cos(tilt)];
    // Tilt around the sight line from the initial camera to this crate.
    // Keep these axes fixed in world space, even at the edge of a wide view.
    const dz = focal - g.z;
    const distance = Math.hypot(g.x, g.y, dz);
    const eye = { x: -g.x / distance, y: -g.y / distance, z: dz / distance };
    const slope = (cos * g.x + sin * g.y) / dz;
    const length = Math.hypot(1, slope);
    const along = { x: cos / length, y: sin / length, z: slope / length };
    const across = {
      x: eye.y * along.z - eye.z * along.y,
      y: eye.z * along.x - eye.x * along.z,
      z: eye.x * along.y - eye.y * along.x,
    };
    function local(u: number, v: number, h: number) {
      const y = v * run - h * rise;
      const z = v * rise + h * run;
      return {
        x: g.x + (u * along.x + y * across.x + z * eye.x) * g.radius,
        y: g.y + (u * along.y + y * across.y + z * eye.y) * g.radius,
        z: g.z + (u * along.z + y * across.z + z * eye.z) * g.radius,
      };
    }
    const arms = files.length > 12 ? 2 : 0;
    const winding = (random() > 0.5 ? 1 : -1) * (3.55 + random() * 0.8);
    const phase = primary ? 0.92 : random() * Math.PI;
    function disc(radius: number, scatter: number, lane = false) {
      const azimuth = arms
        ? phase + (random() < 0.5 ? Math.PI : 0) + winding * Math.log(1 + radius * 4)
        : random() * Math.PI * 2;
      const a = azimuth + normal() * scatter + (lane ? Math.sign(winding) * 0.23 : 0);
      const r = Math.max(0, radius + normal() * (lane ? 0.012 : 0.046));
      const warp = Math.sin(2 * a + phase) * r * r * 0.046;
      // A compact, thick nucleus gives way to a thinner warped stellar disc.
      const thickness = lane ? 0.012 : 0.026 + 0.13 * Math.exp(-r * r * 15) + 0.013 * r;
      return local(Math.cos(a) * r, Math.sin(a) * r, warp + normal() * thickness);
    }
    const stars: GalaxyStar[] = files.map((id, i) => {
      const r = Math.pow((i + 0.5) / files.length, 0.78);
      return { ...disc(r, 0.22 + 0.42 * (1 - r) ** 3), id, flux: 0.58 + random() ** 3 * 0.97 };
    });
    const clouds: GalaxyCloud[] = [];
    const density = 1 / budget;
    for (let i = 0; i < budget; i++) {
      const r = random() ** 0.82;
      const choice = random();
      if (choice < 0.16) {
        // Older stars form a spheroid with a warm core.
        const s = 0.03 + random() ** 2 * 0.2;
        clouds.push({
          ...local(normal() * s, normal() * s, normal() * s * 0.78),
          brush: random() > 0.36 ? amber : white, size: s * 1.45, opacity: 98 * density,
        });
      } else if (choice < 0.39) {
        clouds.push({
          ...disc(r, 0.092, true), brush: dust,
          size: 0.015 + random() * 0.07, opacity: Math.min(0.78, 4450 * density),
        });
      } else {
        const haze = choice < 0.56;
        clouds.push({
          ...disc(r, haze ? 0.54 : 0.13),
          brush: r < 0.24 ? amber : haze ? violet : gas[Math.floor(random() * gas.length)],
          size: haze ? 0.16 + random() * 0.24 : 0.015 + random() ** 2 * 0.107,
          opacity: Math.min(0.55, (haze ? 62 : 2100) * (1 - 0.65 * r) * density),
        });
      }
    }
    // Fine gas structure gives sparse crates a visible disc. Only file stars
    // have hard cores, participate in hit testing or carry a change colour.
    for (let i = 0; i < budget * 0.62; i++) {
      const r = random() ** 0.83;
      clouds.push({
        ...disc(r, 0.28 + 0.18 * random()),
        brush: r < 0.22 ? white : random() < 0.66 ? cool : violet,
        size: 0.005 + random() ** 2 * 0.027, opacity: 0.13 + random() * 0.4,
      });
    }
    return { g, stars, clouds, budget };
  }

  let key = "";
  let layout: ReturnType<typeof layOutGalaxies> | undefined;
  let aspect = 0;
  let volumes: ReturnType<typeof populate>[] = [];
  function paint(brush: HTMLCanvasElement, point: Projection, r: number, opacity: number) {
    ctx.globalAlpha = Math.min(1, opacity);
    ctx.drawImage(brush, point.x - r, point.y - r, r * 2, r * 2);
  }
  return function render(
    summary: ReturnType<typeof galaxySummary>, scope: ReturnType<typeof currentChangeScope>,
    project: Project, focal: number
  ) {
    const { crates, links, counts, inside } = summary;
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    const pixels = (Math.min(width, height) * 0.22 * camera.zoom) / 100;
    const layoutKey = changeEdge.value + "|" + crates.join(",");
    if (!layout || layoutKey !== key) {
      layout = layOutGalaxies(crates, links, focal);
      key = layoutKey;
      aspect = 0;
    }
    if (width / height !== aspect) {
      aspect = width / height;
      const galaxies = frameGalaxies(layout, aspect);
      const largest = galaxies.reduce((a, b) => b.radius > a.radius ? b : a);
      const area = galaxies.reduce((total, g) => total + g.radius ** 2, 0);
      volumes = galaxies.map((g) => populate(g, g === largest,
        Math.round(Math.min(4600, 72 + (12500 * g.radius ** 2) / area)), focal));
    }
    const centres = new Map(volumes.map(({ g }) => [g.crate, project(g.x, g.y, g.z)]));
    const { changed } = scope;
    const connected = new Set<number>();
    if (hoveredGalaxy !== null) {
      connected.add(hoveredGalaxy);
      for (const [a, b] of links) {
        if (a === hoveredGalaxy) connected.add(b);
        if (b === hoveredGalaxy) connected.add(a);
      }
    }
    const ordered = [...volumes].sort((a, b) => centres.get(a.g.crate)!.distance - centres.get(b.g.crate)!.distance);
    const at = (p: Point3) => project(p.x, p.y, p.z);
    for (const { g, stars, clouds, budget } of ordered) {
      const centre = centres.get(g.crate)!;
      const radius = g.radius * pixels * centre.perspective;
      const dim = hoveredGalaxy === null || connected.has(g.crate) ? 1 : 0.2;
      const contrast = Math.min(1, centre.perspective ** 2) * dim;
      const visible = centre.x + radius * 1.6 > 0 && centre.y + radius * 1.6 > 0 &&
        centre.x - radius * 1.6 < width && centre.y - radius * 1.6 < height;
      if (!visible || centre.perspective <= 0) continue;
      const projected = new Map(stars.map((star) => [star.id, at(star)]));
      const lines = inside.get(g.crate) ?? [];
      ctx.lineWidth = 0.6;
      ctx.strokeStyle = "#7fd4ff";
      ctx.globalAlpha = Math.min(0.14, 5 / Math.max(1, lines.length)) * contrast * (hoveredGalaxy === g.crate ? 2 : 1);
      ctx.beginPath();
      for (const [from, to] of lines) {
        const a = projected.get(from);
        const b = projected.get(to);
        if (!a || !b) continue;
        ctx.moveTo(a.x, a.y);
        ctx.lineTo(b.x, b.y);
      }
      ctx.stroke();

      // Composite back to front. Dust in front of the nucleus absorbs light,
      // while the near arm and file stars remain clear of the shadow.
      const layers = Array.from({ length: 20 }, () => [] as [Projection, GalaxyCloud | GalaxyStar][]);
      const layer = (p: Projection) => layers[Math.max(0, Math.min(19, Math.floor(10 + 9 * (p.distance - centre.distance) / g.radius)))];
      // Use fewer, wider gas samples while moving. Always draw every file.
      const stride = movingCamera ? 3 : 1;
      const sampleCount = movingCamera ? budget : clouds.length;
      for (let i = 0; i < sampleCount; i += stride) {
        const cloud = clouds[i];
        const p = at(cloud);
        if (p.perspective <= 0) continue;
        layer(p).push([p, cloud]);
      }
      for (const star of stars) {
        const p = projected.get(star.id)!;
        if (p.perspective <= 0) continue;
        layer(p).push([p, star]);
      }
      const edited = counts.has(g.crate);
      const spacing = radius / Math.sqrt(Math.max(1, stars.length));
      const size = Math.max(0.72, Math.min(1.7, spacing * 0.3));
      let bottom = centre.y + 6;
      let top = centre.y - 6;
      for (const [i, slice] of layers.entries()) {
        const near = 0.52 + i * 0.048;
        if (i === 10) {
          paint(edited ? amber : blue, centre, radius * 0.65, contrast * 0.44);
          paint(edited ? white : cool, centre, Math.max(6, radius * 0.24), contrast);
        }
        if (i === 12) {
          ctx.globalCompositeOperation = "lighter";
          paint(edited ? amber : blue, centre, radius * 0.34, contrast * 0.62);
          paint(edited ? white : cool, centre, Math.max(4, radius * 0.13), contrast * 0.8);
          ctx.globalCompositeOperation = "source-over";
        }
        for (const [p, particle] of slice) {
          if ("brush" in particle) {
            const tint = !edited && particle.brush === amber ? violet : particle.brush;
            const size = particle.size * g.radius * pixels * p.perspective;
            paint(tint, p, Math.max(0.7, size * (movingCamera ? 1.45 : 1)),
              particle.opacity * contrast * near * (movingCamera ? 1.42 : 1));
            continue;
          }
          const hot = changed.has(particle.id);
          const r = size * particle.flux * near * Math.min(1.55, p.perspective);
          const light = dim * Math.min(1, p.perspective ** 1.8) * near;
          paint(hot ? white : cool, p, r * (hot ? 4.4 : 3.1), light * (hot ? 0.82 : 0.42));
          ctx.globalAlpha = Math.min(1, light * (hot ? 1.1 : 0.72));
          ctx.fillStyle = hot ? "#fff5dd" : "#a6d4ff";
          ctx.beginPath();
          ctx.arc(p.x, p.y, Math.max(0.42, r * (hot ? 0.96 : 0.63)), 0, Math.PI * 2);
          ctx.fill();
          bottom = Math.max(bottom, p.y);
          top = Math.min(top, p.y);
        }
      }
      visibleChangeCrates.push({
        ...centre, index: g.crate, count: counts.get(g.crate) ?? 0,
        radius: Math.max(11, radius * 0.56), top, bottom, stars: projected,
      });
    }
    // Pick the frontmost galaxy when the camera lines two of them up.
    visibleChangeCrates.reverse();
    ctx.globalAlpha = 1;
    return centres;
  };
}
