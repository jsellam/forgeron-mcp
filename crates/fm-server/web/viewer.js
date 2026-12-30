// Forgeron MCP live preview: shows the scene as exported (GLB built by the daemon) and
// reloads it whenever an object changes.

import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import { EffectComposer } from 'three/addons/postprocessing/EffectComposer.js';
import { RenderPass } from 'three/addons/postprocessing/RenderPass.js';
import { GTAOPass } from 'three/addons/postprocessing/GTAOPass.js';
import { OutputPass } from 'three/addons/postprocessing/OutputPass.js';
import GUI from 'three/addons/libs/lil-gui.module.min.js';

const ALL = '*';
const STORAGE_KEY = 'forgeron-mcp-preview-settings-v1';
const CLEAR_MS = 1500; // an object that vanished stays on screen this long
const DOWN_MS = 4000; // a daemon that restarts is back before this
const HIGHLIGHT_MS = 1400;

const VIEW_MODES = {
  'Shaded': 'shaded',
  'Shaded + wireframe': 'shaded-wire',
  'Shaded + polygon edges': 'shaded-edges',
  'Wireframe': 'wire',
  'Polygon edges': 'edges',
};
// Views of one map of the materials, unlit: what to show of a material, as a texture or, without
// one, as a value. `data` marks numbers, which are shown without any color conversion, and
// `channel` the one component to show as grey.
const MAP_VIEWS = {
  'map-color': (m) => ({ map: m.map, value: m.color }),
  'map-normal': (m) => ({ map: m.normalMap, value: new THREE.Color(128 / 255, 128 / 255, 1), data: true }),
  'map-roughness': (m) => ({ map: m.roughnessMap, value: new THREE.Color().setScalar(m.roughness), data: true, channel: 1 }),
  'map-metallic': (m) => ({ map: m.metalnessMap, value: new THREE.Color().setScalar(m.metalness), data: true, channel: 2 }),
  'map-occlusion': (m) => ({ map: m.aoMap, value: new THREE.Color(1, 1, 1), data: true, channel: 0 }),
  'map-emissive': (m) => ({ map: m.emissiveMap, value: m.emissive }),
};
const MAP_MODES = {
  'Base color': 'map-color',
  'Normal': 'map-normal',
  'Roughness': 'map-roughness',
  'Metallic': 'map-metallic',
  'Occlusion': 'map-occlusion',
  'Emissive': 'map-emissive',
};
const ENVIRONMENTS = { 'Studio': 'studio', 'Photo studio': 'photo', 'Outdoor': 'outdoor' };
const TONE_MAPPINGS = {
  'Neutral': THREE.NeutralToneMapping,
  'AgX': THREE.AgXToneMapping,
  'ACES Filmic': THREE.ACESFilmicToneMapping,
  'None': THREE.NoToneMapping,
};

const DEFAULTS = {
  object: ALL,
  live: true,
  highlight: true,
  log: true,
  autoRotate: false,

  view: 'shaded',
  lineColor: '#15171a',
  wireColor: '#d5dbe3',
  background: '#2b2f36',
  grid: false,

  environment: true,
  envIntensity: 0.5,
  skyIntensity: 0.7,
  skyColor: '#dde8ff',
  bounceColor: '#6b5a48',
  sunIntensity: 2.4,
  sunColor: '#fff3e0',
  sunAzimuth: 35,
  sunElevation: 50,
  exposure: 1.0,
  toneMapping: 'Neutral',

  // Objects with maps "pbr" only: the others keep the light above.
  pbrEnvironment: 'studio',
  pbrEnvIntensity: 0.7,
  pbrEnvRotation: 0,
  bakedAO: null, // null: follows SSAO, see bakedAO below

  shadows: true,
  shadowSoftness: 3,
  shadowQuality: 2048,
  shadowType: 'pcf',
  shadowBias: -0.0004,

  ground: 'solid',
  groundColor: '#7d838c',
  shadowOpacity: 0.4,

  ao: true,
  aoRadius: 0.35,
  aoIntensity: 1.0,
  aoThickness: 1.0,
  aoFalloff: 1.0,
  aoSamples: 16,
  aoOnly: false,
};

// ------------------------------------------------------------------ settings

const settings = { ...DEFAULTS };
try {
  Object.assign(settings, JSON.parse(localStorage.getItem(STORAGE_KEY) || '{}'));
} catch { /* ignore a corrupt entry */ }
const urlObject = new URLSearchParams(location.search).get('object');
if (urlObject) settings.object = urlObject;

function save() {
  const { object, ...rest } = settings;
  localStorage.setItem(STORAGE_KEY, JSON.stringify(rest));
}

// ------------------------------------------------------------------ renderer

const canvas = document.getElementById('view');
const renderer = new THREE.WebGLRenderer({ canvas, antialias: true, powerPreference: 'high-performance' });
renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
renderer.setSize(window.innerWidth, window.innerHeight);
renderer.outputColorSpace = THREE.SRGBColorSpace;
renderer.shadowMap.enabled = true;
renderer.info.autoReset = false;

const scene = new THREE.Scene();
const camera = new THREE.PerspectiveCamera(40, window.innerWidth / window.innerHeight, 0.01, 1000);
camera.position.set(4, 3, 5);

const controls = new OrbitControls(camera, canvas);
controls.enableDamping = true;
controls.dampingFactor = 0.08;
controls.screenSpacePanning = true;
controls.autoRotateSpeed = 1.5;

const pmrem = new THREE.PMREMGenerator(renderer);
const envMap = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;

// A clear day: blue sky, bright haze around the sun and along the horizon, darker ground. The
// line of the horizon is what makes metal read as metal. The sun itself is the page's sun light:
// the haze is around its default place and does not follow its sliders, as the map is made once.
let outdoorMap = null; // made at its first use
function outdoorEnvironment() {
  if (outdoorMap) return outdoorMap;
  const sky = new THREE.Mesh(new THREE.SphereGeometry(10, 64, 32), new THREE.ShaderMaterial({
    side: THREE.BackSide,
    uniforms: { sun: { value: sunDirection(DEFAULTS) } },
    vertexShader: `
      varying vec3 dir;
      void main() {
        dir = position;
        gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
      }`,
    fragmentShader: `
      uniform vec3 sun;
      varying vec3 dir;
      void main() {
        vec3 d = normalize(dir);
        vec3 sky = mix(vec3(1.75, 1.8, 1.85), vec3(0.42, 0.6, 0.95), pow(max(d.y, 0.0), 0.45));
        float toSun = max(dot(d, sun), 0.0);
        sky += vec3(1.0, 0.86, 0.66) * (1.2 * pow(toSun, 8.0) + 8.0 * pow(toSun, 120.0));
        vec3 ground = mix(vec3(0.36, 0.33, 0.28), vec3(0.6, 0.54, 0.46), sqrt(max(-d.y, 0.0)));
        gl_FragColor = vec4(mix(ground, sky, smoothstep(-0.02, 0.02, d.y)), 1.0);
      }`,
  }));
  const world = new THREE.Scene();
  world.add(sky);
  outdoorMap = pmrem.fromScene(world).texture;
  sky.geometry.dispose();
  sky.material.dispose();
  return outdoorMap;
}

// A photo studio: a gray room, a backdrop and two tall softboxes, which give metal and glass long,
// clean reflections. The places and strengths follow a photographed studio.
let softboxMap = null; // made at its first use
function softboxEnvironment() {
  if (softboxMap) return softboxMap;
  const studio = new THREE.Scene();
  const gray = (v, side = THREE.FrontSide) => new THREE.MeshBasicMaterial({ color: new THREE.Color(v, v, v), side });
  const placed = (mesh, longitude, latitude, distance) => {
    const lon = THREE.MathUtils.degToRad(longitude);
    const lat = THREE.MathUtils.degToRad(latitude);
    mesh.position
      .set(Math.cos(lat) * Math.cos(lon), Math.sin(lat), Math.cos(lat) * Math.sin(lon))
      .multiplyScalar(distance);
    mesh.lookAt(0, 0, 0);
    studio.add(mesh);
  };
  // Two walls, ceiling, floor, two walls.
  studio.add(new THREE.Mesh(
    new THREE.BoxGeometry(14, 9, 14),
    [0.33, 0.33, 0.22, 0.62, 0.3, 0.3].map((v) => gray(v, THREE.BackSide)),
  ));
  placed(new THREE.Mesh(new THREE.PlaneGeometry(6.4, 4.6), gray(0.5)), 68, -4, 6);
  // The light of a softbox: brighter in the middle, soft along its border.
  const softbox = (width, height) => new THREE.Mesh(
    new THREE.PlaneGeometry(width, height),
    new THREE.ShaderMaterial({
      blending: THREE.AdditiveBlending,
      depthWrite: false,
      uniforms: { size: { value: new THREE.Vector2(width, height) } },
      vertexShader: `
        varying vec2 at;
        void main() {
          at = uv * 2.0 - 1.0;
          gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
        }`,
      fragmentShader: `
        uniform vec2 size;
        varying vec2 at;
        void main() {
          vec2 inside = clamp((1.0 - abs(at)) * size / 0.24, 0.0, 1.0);
          float light = min(inside.x, inside.y) * (0.65 + 0.35 * exp(-2.0 * dot(at, at)));
          gl_FragColor = vec4(9.0 * light * vec3(1.0, 1.0, 0.97), 1.0);
        }`,
    }),
  );
  placed(softbox(2.4, 3.6), 4, 22, 4);
  placed(softbox(1.9, 3.2), 141, 24, 4);
  softboxMap = pmrem.fromScene(studio).texture;
  studio.traverse((o) => {
    o.geometry?.dispose();
    for (const m of [o.material ?? []].flat()) m.dispose();
  });
  return softboxMap;
}

const hemi = new THREE.HemisphereLight();
scene.add(hemi);
const sun = new THREE.DirectionalLight();
sun.castShadow = true;
scene.add(sun, sun.target);

const groundMaterials = {
  solid: new THREE.MeshStandardMaterial({ roughness: 1, metalness: 0 }),
  shadow: new THREE.ShadowMaterial({ transparent: true }),
};
const ground = new THREE.Mesh(new THREE.PlaneGeometry(1, 1), groundMaterials.solid);
ground.rotation.x = -Math.PI / 2;
ground.receiveShadow = true;
ground.name = '__ground';
scene.add(ground);

let grid = null;

const modelRoot = new THREE.Group();
scene.add(modelRoot);
let model = null;
const bounds = { center: new THREE.Vector3(), radius: 1, minY: 0, size: new THREE.Vector3(1, 1, 1) };

// Post-processing: scene, SSAO (GTAO), tone mapping + sRGB. A multisampled target keeps antialiasing.
const target = new THREE.WebGLRenderTarget(1, 1, { type: THREE.HalfFloatType, samples: 4 });
const composer = new EffectComposer(renderer, target);
composer.setPixelRatio(renderer.getPixelRatio());
composer.setSize(window.innerWidth, window.innerHeight);
composer.addPass(new RenderPass(scene, camera));
const gtao = new GTAOPass(scene, camera, window.innerWidth, window.innerHeight);
composer.addPass(gtao);
composer.addPass(new OutputPass());

// ------------------------------------------------------------------ apply settings

function pbrEnvironment() {
  switch (settings.pbrEnvironment) {
    case 'photo': return softboxEnvironment();
    case 'outdoor': return outdoorEnvironment();
    default: return envMap;
  }
}

const lineMaterial = new THREE.LineBasicMaterial();
const hiddenMaterial = new THREE.MeshBasicMaterial({ visible: false });

function sunDirection({ sunAzimuth, sunElevation }) {
  const az = THREE.MathUtils.degToRad(sunAzimuth);
  const el = THREE.MathUtils.degToRad(sunElevation);
  return new THREE.Vector3(Math.sin(az) * Math.cos(el), Math.sin(el), Math.cos(az) * Math.cos(el));
}

function applyLighting() {
  scene.background = new THREE.Color(settings.background);
  // Fade the ground into the background far from the model.
  scene.fog = new THREE.Fog(settings.background, bounds.radius * 10, bounds.radius * 30);
  scene.environment = settings.environment ? envMap : null;
  scene.environmentIntensity = settings.envIntensity;
  hemi.intensity = settings.skyIntensity;
  hemi.color.set(settings.skyColor);
  hemi.groundColor.set(settings.bounceColor);
  sun.intensity = settings.sunIntensity;
  sun.color.set(settings.sunColor);
  renderer.toneMappingExposure = settings.exposure;
  applyEffects();
  applyPbr();
  placeSun();
}

// Effects over the whole image. A view of a map shows its values as they are: none there.
function applyEffects() {
  const raw = settings.view in MAP_VIEWS;
  renderer.toneMapping = raw ? THREE.NoToneMapping
    : TONE_MAPPINGS[settings.toneMapping] ?? THREE.NeutralToneMapping;
  gtao.enabled = settings.ao && !raw;
}

// Strength of the baked occlusion. Until the person sets it, it is weaker while SSAO darkens
// the same places.
const bakedAO = {
  get value() { return settings.bakedAO ?? (settings.ao ? 0.5 : 1); },
  set value(v) { settings.bakedAO = v; },
};

const isPbr = (material) => material.userData.maps === 'pbr';

// Metal needs something to reflect. A material's own envMap, its intensity and its rotation
// replace those of the scene, so objects without PBR maps keep the light they always had.
function applyPbr() {
  if (!model) return;
  model.traverse((o) => {
    const m = o.userData.material;
    if (!m || !isPbr(m)) return;
    m.envMap = settings.environment ? pbrEnvironment() : null;
    m.envMapIntensity = settings.pbrEnvIntensity;
    m.envMapRotation.y = THREE.MathUtils.degToRad(settings.pbrEnvRotation);
    m.aoMapIntensity = bakedAO.value;
  });
}

function placeSun() {
  const r = bounds.radius;
  sun.target.position.copy(bounds.center);
  sun.position.copy(bounds.center).addScaledVector(sunDirection(settings), r * 4);
  const cam = sun.shadow.camera;
  const half = r * 1.6;
  cam.left = -half; cam.right = half; cam.top = half; cam.bottom = -half;
  cam.near = r * 0.5; cam.far = r * 8;
  cam.updateProjectionMatrix();
}

let shadowTypeApplied = null;
function applyShadows() {
  sun.castShadow = settings.shadows;
  const type = settings.shadowType === 'vsm' ? THREE.VSMShadowMap : THREE.PCFShadowMap;
  if (shadowTypeApplied !== type) {
    renderer.shadowMap.type = type;
    shadowTypeApplied = type;
    scene.traverse((o) => {
      // The model's own materials too: a view mode may have taken their place.
      for (const m of new Set([o.material, o.userData.material].flat())) if (m) m.needsUpdate = true;
    });
    resetShadowMap();
  }
  if (sun.shadow.mapSize.x !== settings.shadowQuality) {
    sun.shadow.mapSize.set(settings.shadowQuality, settings.shadowQuality);
    resetShadowMap();
  }
  sun.shadow.radius = settings.shadowSoftness;
  sun.shadow.blurSamples = 16;
  sun.shadow.bias = settings.shadowBias;
  sun.shadow.normalBias = 0.01 * bounds.radius;
}

function resetShadowMap() {
  if (sun.shadow.map) {
    sun.shadow.map.dispose();
    sun.shadow.map = null;
  }
}

function applyGround() {
  ground.visible = settings.ground !== 'none';
  ground.material = settings.ground === 'shadow' ? groundMaterials.shadow : groundMaterials.solid;
  groundMaterials.solid.color.set(settings.groundColor);
  groundMaterials.shadow.opacity = settings.shadowOpacity;
  const size = Math.max(bounds.radius * 80, 40); // edges beyond the fog
  ground.scale.set(size, size, 1);
  // A hair below the model so its bottom faces never fight with the ground.
  ground.position.set(bounds.center.x, bounds.minY - bounds.radius * 1e-3, bounds.center.z);

  if (grid) {
    scene.remove(grid);
    grid.geometry.dispose();
    grid.material.dispose();
    grid = null;
  }
  if (settings.grid) {
    // 1 m cells, 10 m major lines unless the model is tiny.
    const extent = Math.max(10, Math.ceil(bounds.radius * 6));
    const cell = bounds.radius < 0.5 ? 0.1 : 1;
    grid = new THREE.GridHelper(extent, Math.round(extent / cell), 0x9aa0a8, 0x50555e);
    grid.material.transparent = true;
    grid.material.opacity = 0.5;
    grid.position.set(0, bounds.minY + bounds.radius * 1e-3, 0);
    scene.add(grid);
  }
}

function applyAO() {
  applyEffects();
  applyPbr();
  bakedAOCtrl.updateDisplay();
  gtao.blendIntensity = settings.aoIntensity;
  gtao.output = settings.aoOnly ? GTAOPass.OUTPUT.Denoise : GTAOPass.OUTPUT.Default;
  gtao.updateGtaoMaterial({
    radius: settings.aoRadius,
    thickness: settings.aoThickness,
    distanceExponent: settings.aoFalloff,
    samples: settings.aoSamples,
    scale: 1,
  });
}

// The material of `mesh` in a view of a map; one per mesh, reused by the other views.
function mapMaterial(mesh, view) {
  const ud = mesh.userData;
  const source = ud.material;
  const { map, value, data = false, channel = -1 } = view(source);
  ud.unlit ??= new THREE.ShaderMaterial({
    uniforms: {
      map: { value: null }, hasMap: { value: false }, value: { value: null },
      data: { value: false }, channel: { value: -1 },
    },
    vertexShader: `
      varying vec2 vMapUv;
      void main() {
        vMapUv = uv;
        gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
      }`,
    // The last pass encodes the whole image as sRGB, which gives colors their stored values
    // back. Numbers are decoded here, for the same result.
    fragmentShader: `
      uniform sampler2D map;
      uniform bool hasMap;
      uniform vec3 value;
      uniform bool data;
      uniform int channel;
      varying vec2 vMapUv;
      void main() {
        vec3 c = hasMap ? texture2D(map, vMapUv).rgb : value;
        if (channel >= 0) c = vec3(channel == 0 ? c.r : channel == 1 ? c.g : c.b);
        if (data) c = sRGBTransferEOTF(vec4(c, 1.0)).rgb;
        gl_FragColor = vec4(c, 1.0);
      }`,
    side: source.side,
    polygonOffset: true,
    polygonOffsetFactor: source.polygonOffsetFactor,
    polygonOffsetUnits: source.polygonOffsetUnits,
  });
  const u = ud.unlit.uniforms;
  u.map.value = map;
  u.hasMap.value = Boolean(map);
  u.value.value = value;
  u.data.value = data;
  u.channel.value = channel;
  return ud.unlit;
}

function applyView() {
  const mode = settings.view;
  const mapView = MAP_VIEWS[mode];
  applyEffects();
  // Dark lines over the shaded model, light ones when they are drawn alone.
  lineMaterial.color.set(mode.startsWith('shaded') ? settings.lineColor : settings.wireColor);
  if (!model) return;
  const lines = mode === 'shaded-wire' || mode === 'wire' ? 'wire'
    : mode === 'shaded-edges' || mode === 'edges' ? 'edges' : null;
  const solid = mode.startsWith('shaded') || Boolean(mapView);
  model.traverse((o) => {
    if (!o.isMesh || o.userData.overlay) return;
    const ud = o.userData;
    o.material = mapView ? mapMaterial(o, mapView) : solid ? ud.material : hiddenMaterial;
    o.castShadow = solid;
    for (const kind of ['wire', 'edges']) {
      if (kind === lines && !ud[kind]) {
        const geo = kind === 'wire'
          ? new THREE.WireframeGeometry(o.geometry)
          : new THREE.EdgesGeometry(o.geometry, 1);
        ud[kind] = new THREE.LineSegments(geo, lineMaterial);
        ud[kind].raycast = () => {};
        o.add(ud[kind]);
      }
      if (ud[kind]) ud[kind].visible = kind === lines;
    }
  });
}

function applyAll() {
  applyLighting();
  applyShadows();
  applyGround();
  applyAO();
  applyView();
  controls.autoRotate = settings.autoRotate;
}

// ------------------------------------------------------------------ model

const loader = new GLTFLoader();
const maxAnisotropy = renderer.capabilities.getMaxAnisotropy();
const stats = { faces: 0, triangles: 0, vertices: 0, meshes: 0, materials: 0 };
let loadedKey = null; // what is on screen: objects with their version and revision
let loading = false;

function disposeModel() {
  if (!model) return;
  endHighlight();
  modelRoot.remove(model);
  model.traverse((o) => {
    if (o.geometry) o.geometry.dispose();
    const ud = o.userData;
    for (const kind of ['wire', 'edges']) if (ud[kind]) ud[kind].geometry.dispose();
    ud.unlit?.dispose();
    for (const m of [].concat(ud.material ?? [])) {
      m.envMap = null; // shared by every model
      for (const v of Object.values(m)) if (v && v.isTexture) v.dispose();
      m.dispose();
    }
  });
  model = null;
}

// Load what `key` names. The key is the one known before the request: if the object changed
// meanwhile, the next event brings another key, and the model is loaded once more.
async function loadModel(key) {
  loading = true;
  const started = performance.now();
  const wanted = settings.object;
  const changes = new Map(toHighlight); // edits this load will show
  toHighlight.clear();
  setStatus('loading', 'loading');
  try {
    const query = wanted === ALL ? '' : `?objects=${encodeURIComponent(wanted)}`;
    const res = await fetch(`api/model.glb${query}`, { cache: 'no-store' });
    if (!res.ok) {
      const body = await res.json().catch(() => ({}));
      loadedKey = key;
      clearSoon(escapeHtml(body.message || body.error || `HTTP ${res.status}`));
      return;
    }
    const versions = res.headers.get('x-forgeron-mcp-versions') || '';
    const faces = Number(res.headers.get('x-forgeron-mcp-faces') || 0);
    const buffer = await res.arrayBuffer();
    const gltf = await loader.parseAsync(buffer, '');
    if (settings.object !== wanted) return; // another object was chosen meanwhile
    const first = !model;
    disposeModel();
    model = gltf.scene;
    let triangles = 0, vertices = 0, meshes = 0;
    const materials = new Set();
    model.traverse((o) => {
      if (!o.isMesh) return;
      meshes++;
      o.castShadow = true;
      o.receiveShadow = true;
      for (const m of [].concat(o.material)) {
        materials.add(m);
        // Push faces back a little so wire overlays draw on top without fighting.
        m.polygonOffset = true;
        m.polygonOffsetFactor = 1;
        m.polygonOffsetUnits = 1;
        // Keep fine maps sharp at grazing angles.
        if (isPbr(m)) {
          for (const v of Object.values(m)) if (v && v.isTexture) v.anisotropy = maxAnisotropy;
        }
      }
      o.userData.material = o.material;
      const g = o.geometry;
      vertices += g.attributes.position.count;
      triangles += (g.index ? g.index.count : g.attributes.position.count) / 3;
    });
    Object.assign(stats, { faces, triangles, vertices, meshes, materials: materials.size });
    modelRoot.add(model);
    computeBounds();
    loadedKey = key;
    keepModel();
    hideMessage();
    applyAll();
    followModel();
    if (!first) highlight(changes); // in a first model everything is new
    updateStats(versions);
  } catch (e) {
    // The daemon may have stopped in the middle: the events tell when to try again.
    if (connected) {
      loadedKey = key;
      showMessage(`Could not load the model: ${escapeHtml(String(e.message || e))}`);
    }
  } finally {
    // Leave the daemon to the agent at least half of the time when edits come in fast.
    const pause = Math.min(performance.now() - started, 1000);
    setTimeout(() => { loading = false; showStatus(); sync(); }, pause);
    showStatus();
  }
}

// An object that is deleted and built again disappears, or is empty, for a moment: keep the
// last model on screen a little before clearing the view.
let clearTimer = null;
function clearSoon(html) {
  const clear = () => {
    clearTimer = null;
    disposeModel();
    updateStats(null);
    showMessage(html);
  };
  clearTimeout(clearTimer);
  clearTimer = setTimeout(clear, model ? CLEAR_MS : 0);
}
function keepModel() {
  clearTimeout(clearTimer);
  clearTimer = null;
}

function computeBounds() {
  const box = new THREE.Box3().setFromObject(modelRoot);
  if (box.isEmpty()) box.set(new THREE.Vector3(-0.5, 0, -0.5), new THREE.Vector3(0.5, 1, 0.5));
  box.getCenter(bounds.center);
  box.getSize(bounds.size);
  bounds.radius = Math.max(bounds.size.length() / 2, 0.05);
  bounds.minY = box.min.y;
}

// The camera belongs to the person: once they moved it, only F, the panel or choosing another
// object frames the model again. Until then it follows the model as it grows.
let userMoved = false;
let framed = null; // bounds the camera was last placed for
let flight = null; // camera movement in progress
controls.addEventListener('start', () => { userMoved = true; flight = null; });

function frameModel() {
  userMoved = false;
  flight = null;
  // Front three-quarter view (assets face +Z).
  placeCamera(new THREE.Vector3(0.75, 0.55, 1).normalize());
}

function cameraFor(dir) {
  const fov = THREE.MathUtils.degToRad(camera.fov);
  const fit = bounds.radius / Math.sin(Math.min(fov, fov * camera.aspect) / 2);
  return bounds.center.clone().addScaledVector(dir, fit * 1.35);
}

function setClipping() {
  camera.near = bounds.radius / 100;
  camera.far = bounds.radius * 200;
  camera.updateProjectionMatrix();
}

function placeCamera(dir) {
  camera.position.copy(cameraFor(dir));
  controls.target.copy(bounds.center);
  framed = { center: bounds.center.clone(), radius: bounds.radius };
  setClipping();
  controls.update();
}

// After a load: frame a first model, glide to one that outgrew the view, else stay put.
function followModel() {
  setClipping();
  if (!framed) { frameModel(); return; }
  if (userMoved) return;
  const moved = bounds.center.distanceTo(framed.center) > 0.12 * framed.radius;
  const resized = Math.abs(bounds.radius / framed.radius - 1) > 0.12;
  if (!moved && !resized) return;
  const dir = camera.position.clone().sub(controls.target).normalize();
  framed = { center: bounds.center.clone(), radius: bounds.radius };
  flight = {
    start: performance.now(),
    from: camera.position.clone(), to: cameraFor(dir),
    targetFrom: controls.target.clone(), targetTo: bounds.center.clone(),
  };
}

function fly(now) {
  if (!flight) return;
  const t = Math.min((now - flight.start) / 500, 1);
  const k = t * t * (3 - 2 * t);
  camera.position.lerpVectors(flight.from, flight.to, k);
  controls.target.lerpVectors(flight.targetFrom, flight.targetTo, k);
  if (t === 1) flight = null;
}

// ------------------------------------------------------------------ highlight

const highlightMaterial = new THREE.MeshBasicMaterial({
  color: 0x4cc3ff, transparent: true, opacity: 0, depthWrite: false, fog: false, toneMapped: false,
  polygonOffset: true, polygonOffsetFactor: -1, polygonOffsetUnits: -1,
});
const toHighlight = new Map(); // object name -> names of its changed nodes, not shown yet
let overlays = [];
let highlightStart = 0;

function gltfName(o) { return o.userData.name ?? o.name; }

function findNode(root, name) {
  let found = null;
  root.traverse((o) => { if (!found && gltfName(o) === name) found = o; });
  return found;
}

// Meshes of a node itself; those below it when it has none (a pivot that moved its parts).
function meshesOf(node) {
  const own = [];
  const walk = (o) => {
    if (o.isMesh) own.push(o);
    for (const c of o.children) if (c.userData.name === undefined) walk(c);
  };
  walk(node);
  if (!own.length) node.traverse((o) => { if (o.isMesh) own.push(o); });
  return own;
}

function endHighlight() {
  for (const o of overlays) o.removeFromParent(); // the geometry belongs to the model
  overlays = [];
}

function highlight(changes) {
  if (!model || !changes.size) return;
  const meshes = new Set();
  if (settings.highlight) {
    for (const [object, nodes] of changes) {
      const root = findNode(model, object);
      if (!root) continue;
      for (const n of nodes) {
        const node = findNode(root, n);
        if (node) for (const m of meshesOf(node)) if (!m.userData.overlay) meshes.add(m);
      }
    }
  }
  if (!meshes.size) return;
  endHighlight();
  for (const m of meshes) {
    const o = new THREE.Mesh(m.geometry, highlightMaterial);
    o.userData.overlay = true;
    o.raycast = () => {};
    m.add(o);
    overlays.push(o);
  }
  highlightStart = performance.now();
}

function animateHighlight(now) {
  if (!overlays.length) return;
  const t = (now - highlightStart) / HIGHLIGHT_MS;
  if (t >= 1) endHighlight();
  else highlightMaterial.opacity = 0.55 * (1 - t) ** 1.5;
}

// ------------------------------------------------------------------ activity log

const LOG_ROWS = 8;
let log = [];
let lastSeq = 0;

function describe(a) {
  const nodes = a.nodes ?? [];
  const shown = nodes.length > 3 ? `${nodes.slice(0, 2).join(', ')} +${nodes.length - 2}` : nodes.join(', ');
  if (a.previous_name) return `${a.previous_name} → ${a.object}`;
  // A lone root node bears the object's name: do not say it twice.
  const where = shown && shown !== a.object ? `${a.object} › ${shown}` : a.object;
  return a.note ? `${where} · ${a.note}` : where;
}

function addActivity(entries) {
  for (const a of entries) {
    if (a.seq <= lastSeq) continue;
    lastSeq = a.seq;
    const text = describe(a);
    const last = log[0];
    if (last && last.a.tool === a.tool && last.text === text && last.a.agent === a.agent) {
      Object.assign(last, { a, count: last.count + 1 });
    } else {
      log.unshift({ a, text, count: 1 });
    }
    if (a.previous_name && settings.object === a.previous_name) followRename(a.object);
    if (a.nodes) {
      const set = toHighlight.get(a.object) ?? new Set();
      for (const n of a.nodes) set.add(n);
      toHighlight.set(a.object, set);
    }
  }
  log = log.slice(0, LOG_ROWS);
  showLog();
}

function showLog() {
  const el = document.getElementById('log');
  el.classList.toggle('show', settings.log && log.length > 0);
  el.replaceChildren(...log.map(({ a, text, count }) => {
    const row = document.createElement('button');
    const cell = (cls, t) => {
      const c = document.createElement('span');
      c.className = cls;
      c.textContent = t;
      row.append(c);
    };
    cell('time', new Date(a.time_ms).toLocaleTimeString([], { hour12: false }));
    cell('tool', count > 1 ? `${a.tool} ×${count}` : a.tool);
    cell('what', text);
    cell('ver', `v${a.version}`);
    row.title = [
      a.note, a.nodes?.length ? `Changed: ${a.nodes.join(', ')}` : null, a.agent ? `By ${a.agent}` : null,
      'Click to show this object',
    ].filter(Boolean).join('\n');
    row.onclick = () => {
      if (settings.object === a.object || !sceneObjects.some((o) => o.name === a.object)) return;
      settings.object = a.object;
      objectCtrl.updateDisplay();
      selectObject();
    };
    return row;
  }));
}

// ------------------------------------------------------------------ HUD

const $ = (id) => document.getElementById(id);
const fmt = (n) => Math.round(n).toLocaleString('en-US');
const messageEl = $('message');

function escapeHtml(s) {
  return s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
}
function showMessage(html, where) {
  messageEl.innerHTML = html;
  messageEl.className = where === 'top' ? 'show top' : 'show';
}
function hideMessage() {
  messageEl.classList.remove('show');
}

function setStatus(kind, text) {
  const el = $('status');
  el.className = kind;
  $('status-text').textContent = text ?? kind;
}

function updateStats(key) {
  const label = settings.object === ALL ? 'All objects' : settings.object;
  $('hud-name').textContent = label;
  $('hud-name').title = label;
  const versions = key ? key.split(',').filter(Boolean) : [];
  $('hud-version').textContent = settings.object !== ALL && versions.length === 1
    ? `v${versions[0].split(':').pop()}`
    : versions.length ? `${versions.length} objects` : '';
  if (!key) {
    for (const id of ['s-faces', 's-tris', 's-verts', 's-meshes', 's-calls-model']) $(id).textContent = '–';
    return;
  }
  $('s-faces').textContent = fmt(stats.faces);
  $('s-tris').textContent = fmt(stats.triangles);
  $('s-verts').textContent = fmt(stats.vertices);
  $('s-meshes').textContent = `${fmt(stats.meshes)} · ${fmt(stats.materials)}`;
  $('s-calls-model').textContent = fmt(stats.meshes);
}

// ------------------------------------------------------------------ live updates

let connected = false;
let sceneObjects = [];
let instance = null; // daemon process the edit numbers belong to
let serverVersion = null;
let events = null;
let retryTimer = null;
let downSince = null;

function showStatus() {
  if (!connected) setStatus('down', downSince && performance.now() - downSince > DOWN_MS ? 'disconnected' : 'reconnecting');
  else if (loading) setStatus('loading', 'loading');
  else setStatus(settings.live ? 'live' : 'paused');
}

// The daemon pushes the scene after every edit. A hidden tab closes the stream, so that a
// forgotten page does not keep the daemon running.
function connect() {
  clearTimeout(retryTimer);
  events?.close();
  events = null;
  if (document.hidden) return;
  const es = new EventSource('api/events');
  events = es;
  es.onmessage = (e) => {
    if (es === events) receive(JSON.parse(e.data));
  };
  es.onerror = () => {
    if (es !== events) return;
    es.close();
    events = null;
    connected = false;
    downSince ??= performance.now();
    showStatus();
    // The next daemon of this project comes back at the same address.
    const down = performance.now() - downSince;
    if (down > DOWN_MS) {
      showMessage('The Forgeron MCP daemon stopped.<br><small>The page reconnects when it runs again. '
        + 'If it does not, run <code>forgeron-mcp preview</code>.</small>', 'top');
    }
    retryTimer = setTimeout(connect, down > 60000 ? 3000 : 700);
  };
}

function receive(data) {
  if (serverVersion && serverVersion !== data.version) { location.reload(); return; }
  serverVersion = data.version;
  if (!connected) {
    connected = true;
    downSince = null;
    hideMessage();
    document.title = data.project ? `${data.project} · Forgeron MCP preview` : 'Forgeron MCP preview';
  }
  if (instance !== data.instance) {
    instance = data.instance;
    lastSeq = 0;
  }
  sceneObjects = data.objects;
  addActivity(data.activity);
  refreshObjectList();
  sync();
  showStatus();
}

// Bring the view in line with the scene last received.
function sync(force = false) {
  if (!connected) return;
  if (!settings.live && !force && loadedKey !== null) return;
  const shown = settings.object === ALL ? sceneObjects : sceneObjects.filter((o) => o.name === settings.object);
  const faces = shown.reduce((n, o) => n + o.faces, 0);
  if (!faces) {
    const key = `empty ${settings.object} ${shown.length} ${sceneObjects.length}`;
    if (key === loadedKey) return;
    loadedKey = key;
    clearSoon(!sceneObjects.length
      ? 'No objects yet.<br><small>The view updates as soon as one is created.</small>'
      : !shown.length
        ? `Object <code>${escapeHtml(settings.object)}</code> does not exist (any more).<br><small>Pick another one in the panel.</small>`
        : 'Nothing to show yet: no geometry.<br><small>The view updates as soon as some is added.</small>');
    return;
  }
  if (loading) return; // called again at the end of the load
  // The revision tells an object from one deleted and built again up to the same version.
  const key = `${instance} ${shown.map((o) => `${o.name}:${o.version}:${o.revision}`).join(',')}`;
  if (key !== loadedKey) loadModel(key);
  else {
    highlight(toHighlight);
    toHighlight.clear();
  }
}

document.addEventListener('visibilitychange', connect);

// ------------------------------------------------------------------ panel

const gui = new GUI({ title: 'Forgeron MCP preview' });
const onChange = (fn) => () => { fn(); save(); };

const fModel = gui.addFolder('Model');
let objectCtrl = fModel.add(settings, 'object', { 'All objects': ALL }).name('Object');
let objectListKey = '';
function refreshObjectList() {
  const names = sceneObjects.map((o) => o.name);
  const listKey = names.join('\n');
  if (listKey === objectListKey) return;
  objectListKey = listKey;
  const opts = { 'All objects': ALL };
  for (const n of names) opts[n] = n;
  if (settings.object !== ALL && !names.includes(settings.object)) opts[`${settings.object} (missing)`] = settings.object;
  objectCtrl = objectCtrl.options(opts).name('Object').onChange(selectObject);
  // Keep the dropdown first in its folder.
  objectCtrl.domElement.parentElement.prepend(objectCtrl.domElement);
}
function selectObject() {
  const url = new URL(location.href);
  if (settings.object === ALL) url.searchParams.delete('object');
  else url.searchParams.set('object', settings.object);
  history.replaceState(null, '', url);
  loadedKey = null;
  framed = null;
  toHighlight.clear();
  keepModel();
  disposeModel();
  sync(true);
}
function followRename(name) {
  settings.object = name;
  const url = new URL(location.href);
  url.searchParams.set('object', name);
  history.replaceState(null, '', url);
}
objectCtrl.onChange(selectObject);
fModel.add(settings, 'live').name('Live update').onChange(onChange(() => {
  showStatus();
  if (settings.live) sync();
}));
fModel.add(settings, 'autoRotate').name('Auto-rotate').onChange(onChange(() => { controls.autoRotate = settings.autoRotate; }));
fModel.add(settings, 'highlight').name('Highlight changes').onChange(save);
fModel.add(settings, 'log').name('Activity log').onChange(onChange(showLog));
fModel.add({ frame: frameModel }, 'frame').name('Frame model  (F)');
fModel.add({ reload: () => { loadedKey = null; sync(true); } }, 'reload').name('Reload');
fModel.add({ shot: screenshot }, 'shot').name('Save screenshot');

const fView = gui.addFolder('View');
const viewCtrl = fView.add(settings, 'view', { ...VIEW_MODES, ...MAP_MODES }).name('Mode  (W)').onChange(onChange(applyView));
fView.addColor(settings, 'lineColor').name('Lines over shading').onChange(onChange(applyView));
fView.addColor(settings, 'wireColor').name('Lines alone').onChange(onChange(applyView));
fView.addColor(settings, 'background').name('Background').onChange(onChange(applyLighting));
fView.add(settings, 'grid').name('Grid').onChange(onChange(applyGround));

const fLight = gui.addFolder('Lighting');
fLight.add(settings, 'sunIntensity', 0, 8, 0.05).name('Sun intensity').onChange(onChange(applyLighting));
fLight.addColor(settings, 'sunColor').name('Sun color').onChange(onChange(applyLighting));
fLight.add(settings, 'sunAzimuth', -180, 180, 1).name('Sun azimuth °').onChange(onChange(applyLighting));
fLight.add(settings, 'sunElevation', 2, 90, 1).name('Sun elevation °').onChange(onChange(applyLighting));
fLight.add(settings, 'skyIntensity', 0, 4, 0.05).name('Sky intensity').onChange(onChange(applyLighting));
fLight.addColor(settings, 'skyColor').name('Sky color').onChange(onChange(applyLighting));
fLight.addColor(settings, 'bounceColor').name('Ground bounce').onChange(onChange(applyLighting));
fLight.add(settings, 'environment').name('Environment light').onChange(onChange(applyLighting));
fLight.add(settings, 'envIntensity', 0, 3, 0.05).name('Environment intensity').onChange(onChange(applyLighting));
fLight.add(settings, 'exposure', 0.1, 3, 0.05).name('Exposure').onChange(onChange(applyLighting));
fLight.add(settings, 'toneMapping', Object.keys(TONE_MAPPINGS)).name('Tone mapping').onChange(onChange(applyLighting));

const fPbr = gui.addFolder('PBR objects');
fPbr.add(settings, 'pbrEnvironment', ENVIRONMENTS).name('Environment').onChange(onChange(applyPbr));
fPbr.add(settings, 'pbrEnvIntensity', 0, 3, 0.05).name('Intensity').onChange(onChange(applyPbr));
fPbr.add(settings, 'pbrEnvRotation', -180, 180, 1).name('Rotation °').onChange(onChange(applyPbr));
const bakedAOCtrl = fPbr.add(bakedAO, 'value', 0, 1, 0.01).name('Baked occlusion').onChange(onChange(applyPbr));

const fShadow = gui.addFolder('Cast shadow');
fShadow.add(settings, 'shadows').name('Enabled').onChange(onChange(applyShadows));
fShadow.add(settings, 'shadowSoftness', 0, 12, 0.5).name('Softness').onChange(onChange(applyShadows));
fShadow.add(settings, 'shadowQuality', { '1024': 1024, '2048': 2048, '4096': 4096 }).name('Resolution').onChange(onChange(applyShadows));
fShadow.add(settings, 'shadowType', { 'PCF': 'pcf', 'VSM (smoother)': 'vsm' }).name('Filter').onChange(onChange(applyShadows));
fShadow.add(settings, 'shadowBias', -0.005, 0.005, 0.0001).name('Bias').onChange(onChange(applyShadows));

const fGround = gui.addFolder('Ground');
fGround.add(settings, 'ground', { 'Solid': 'solid', 'Shadow only': 'shadow', 'None': 'none' }).name('Ground').onChange(onChange(applyGround));
fGround.addColor(settings, 'groundColor').name('Color').onChange(onChange(applyGround));
fGround.add(settings, 'shadowOpacity', 0, 1, 0.01).name('Shadow opacity').onChange(onChange(applyGround));

const fAO = gui.addFolder('SSAO');
fAO.add(settings, 'ao').name('Enabled').onChange(onChange(applyAO));
fAO.add(settings, 'aoRadius', 0.01, 3, 0.01).name('Radius (m)').onChange(onChange(applyAO));
fAO.add(settings, 'aoIntensity', 0, 2, 0.01).name('Intensity').onChange(onChange(applyAO));
fAO.add(settings, 'aoThickness', 0.01, 10, 0.01).name('Thickness').onChange(onChange(applyAO));
fAO.add(settings, 'aoFalloff', 1, 4, 0.01).name('Falloff').onChange(onChange(applyAO));
fAO.add(settings, 'aoSamples', [8, 16, 24, 32]).name('Samples').onChange(onChange(applyAO));
fAO.add(settings, 'aoOnly').name('Show AO only').onChange(onChange(applyAO));

gui.add({ reset: () => {
  const keep = settings.object;
  Object.assign(settings, DEFAULTS, { object: keep });
  gui.controllersRecursive().forEach((c) => c.updateDisplay());
  save();
  applyAll();
  showLog();
  showStatus();
  sync();
} }, 'reset').name('Reset settings');

for (const f of [fShadow, fGround, fAO]) f.close();

// ------------------------------------------------------------------ input, resize, loop

window.addEventListener('keydown', (e) => {
  if (e.target.closest && e.target.closest('.lil-gui')) return;
  if (e.metaKey || e.ctrlKey || e.altKey) return;
  if (e.key === 'f' || e.key === 'F') frameModel();
  if (e.key === 'w' || e.key === 'W') {
    const modes = Object.values(VIEW_MODES); // from a view of a map, back to the first
    settings.view = modes[(modes.indexOf(settings.view) + 1) % modes.length];
    viewCtrl.updateDisplay();
    applyView();
    save();
  }
});

window.addEventListener('resize', () => {
  const w = window.innerWidth, h = window.innerHeight;
  camera.aspect = w / h;
  camera.updateProjectionMatrix();
  renderer.setSize(w, h);
  composer.setSize(w, h);
});

function screenshot() {
  render();
  const a = document.createElement('a');
  const name = settings.object === ALL ? 'scene' : settings.object;
  a.download = `${name}-preview.png`;
  a.href = renderer.domElement.toDataURL('image/png');
  a.click();
}

function render() {
  renderer.info.reset();
  composer.render();
}

let frames = 0, renderMs = 0, lastHud = performance.now();
function loop() {
  const t0 = performance.now();
  fly(t0);
  animateHighlight(t0);
  controls.update();
  render();
  renderMs += performance.now() - t0;
  frames++;
  const elapsed = t0 - lastHud;
  if (elapsed > 500) {
    $('s-calls-frame').textContent = fmt(renderer.info.render.calls);
    $('s-fps').textContent = `${Math.round((frames * 1000) / elapsed)} fps · ${(renderMs / frames).toFixed(1)} ms`;
    frames = 0; renderMs = 0; lastHud = t0;
  }
  requestAnimationFrame(loop);
}

applyAll();
updateStats(null);
connect();
loop();
