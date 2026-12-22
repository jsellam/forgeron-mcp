// MeshForge live preview: shows the scene as exported (GLB built by the daemon) and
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
const STORAGE_KEY = 'meshforge-preview-settings-v1';
const POLL_MS = 1000;

const VIEW_MODES = {
  'Shaded': 'shaded',
  'Shaded + wireframe': 'shaded-wire',
  'Shaded + polygon edges': 'shaded-edges',
  'Wireframe': 'wire',
  'Polygon edges': 'edges',
};
const TONE_MAPPINGS = {
  'Neutral': THREE.NeutralToneMapping,
  'AgX': THREE.AgXToneMapping,
  'ACES Filmic': THREE.ACESFilmicToneMapping,
  'None': THREE.NoToneMapping,
};

const DEFAULTS = {
  object: ALL,
  live: true,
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

const envMap = new THREE.PMREMGenerator(renderer).fromScene(new RoomEnvironment(), 0.04).texture;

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

const lineMaterial = new THREE.LineBasicMaterial();
const hiddenMaterial = new THREE.MeshBasicMaterial({ visible: false });

function sunDirection() {
  const az = THREE.MathUtils.degToRad(settings.sunAzimuth);
  const el = THREE.MathUtils.degToRad(settings.sunElevation);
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
  renderer.toneMapping = TONE_MAPPINGS[settings.toneMapping] ?? THREE.NeutralToneMapping;
  renderer.toneMappingExposure = settings.exposure;
  placeSun();
}

function placeSun() {
  const r = bounds.radius;
  sun.target.position.copy(bounds.center);
  sun.position.copy(bounds.center).addScaledVector(sunDirection(), r * 4);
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
      if (o.material) for (const m of [].concat(o.material)) m.needsUpdate = true;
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
  gtao.enabled = settings.ao;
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

function applyView() {
  const mode = settings.view;
  // Dark lines over the shaded model, light ones when they are drawn alone.
  lineMaterial.color.set(mode.startsWith('shaded') ? settings.lineColor : settings.wireColor);
  if (!model) return;
  const lines = mode === 'shaded-wire' || mode === 'wire' ? 'wire'
    : mode === 'shaded-edges' || mode === 'edges' ? 'edges' : null;
  const solid = mode.startsWith('shaded');
  model.traverse((o) => {
    if (!o.isMesh) return;
    const ud = o.userData;
    o.material = solid ? ud.material : hiddenMaterial;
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
const stats = { faces: 0, triangles: 0, vertices: 0, meshes: 0, materials: 0 };
let loadedKey = null; // "name:version,..." of what is on screen
let loading = false;

function disposeModel() {
  if (!model) return;
  modelRoot.remove(model);
  model.traverse((o) => {
    if (o.geometry) o.geometry.dispose();
    const ud = o.userData;
    for (const kind of ['wire', 'edges']) if (ud[kind]) ud[kind].geometry.dispose();
    for (const m of [].concat(ud.material ?? [])) {
      for (const v of Object.values(m)) if (v && v.isTexture) v.dispose();
      m.dispose();
    }
  });
  model = null;
}

function selectedNames(sceneObjects) {
  return settings.object === ALL ? sceneObjects.map((o) => o.name) : [settings.object];
}

async function loadModel(expectedKey, { frame }) {
  loading = true;
  setStatus('loading', 'loading');
  try {
    const query = settings.object === ALL ? '' : `?objects=${encodeURIComponent(settings.object)}`;
    const res = await fetch(`api/model.glb${query}`, { cache: 'no-store' });
    if (!res.ok) {
      const body = await res.json().catch(() => ({}));
      const msg = body.message || body.error || `HTTP ${res.status}`;
      disposeModel();
      updateStats(null);
      loadedKey = expectedKey;
      showMessage(res.status === 422 ? emptyMessage(msg) : escapeHtml(msg));
      return;
    }
    const key = res.headers.get('x-meshforge-versions') || '';
    const faces = Number(res.headers.get('x-meshforge-faces') || 0);
    const buffer = await res.arrayBuffer();
    const gltf = await loader.parseAsync(buffer, '');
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
    hideMessage();
    applyAll();
    if (frame) frameModel();
    updateStats(key);
  } catch (e) {
    showMessage(`Could not load the model: ${escapeHtml(String(e.message || e))}`);
  } finally {
    loading = false;
    setStatus(connected ? (settings.live ? 'live' : 'paused') : 'down');
  }
}

function computeBounds() {
  const box = new THREE.Box3().setFromObject(modelRoot);
  if (box.isEmpty()) box.set(new THREE.Vector3(-0.5, 0, -0.5), new THREE.Vector3(0.5, 1, 0.5));
  box.getCenter(bounds.center);
  box.getSize(bounds.size);
  bounds.radius = Math.max(bounds.size.length() / 2, 0.05);
  bounds.minY = box.min.y;
}

function frameModel() {
  const fov = THREE.MathUtils.degToRad(camera.fov);
  const fit = bounds.radius / Math.sin(Math.min(fov, fov * camera.aspect) / 2);
  const dir = new THREE.Vector3(0.75, 0.55, 1).normalize(); // front three-quarter view (assets face +Z)
  camera.position.copy(bounds.center).addScaledVector(dir, fit * 1.35);
  camera.near = bounds.radius / 100;
  camera.far = bounds.radius * 200;
  camera.updateProjectionMatrix();
  controls.target.copy(bounds.center);
  controls.update();
}

// ------------------------------------------------------------------ HUD

const $ = (id) => document.getElementById(id);
const fmt = (n) => Math.round(n).toLocaleString('en-US');
const messageEl = $('message');

function escapeHtml(s) {
  return s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
}
function emptyMessage(msg) {
  return `${escapeHtml(msg)}<br><small>The view updates as soon as geometry is added.</small>`;
}
function showMessage(html) {
  messageEl.innerHTML = html;
  messageEl.classList.add('show');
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

async function poll(force = false) {
  if (document.hidden && !force) return;
  let data;
  try {
    const res = await fetch('api/scene', { cache: 'no-store' });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    data = await res.json();
  } catch {
    if (connected || force) {
      connected = false;
      setStatus('down', 'disconnected');
      showMessage('The MeshForge daemon stopped.<br>Run <code>meshforge preview</code> to open a new preview.');
    }
    return;
  }
  const wasDown = !connected;
  connected = true;
  if (wasDown) {
    hideMessage();
    setStatus(settings.live ? 'live' : 'paused');
    document.title = data.project ? `${data.project} · MeshForge preview` : 'MeshForge preview';
  }
  sceneObjects = data.objects;
  refreshObjectList();
  if (!sceneObjects.length) {
    disposeModel();
    loadedKey = '';
    updateStats(null);
    showMessage('No objects yet.<br><small>The view updates as soon as one is created.</small>');
    return;
  }
  if (settings.object !== ALL && !sceneObjects.some((o) => o.name === settings.object)) {
    showMessage(`Object <code>${escapeHtml(settings.object)}</code> does not exist (any more).<br><small>Pick another one in the panel.</small>`);
    disposeModel();
    loadedKey = null;
    updateStats(null);
    return;
  }
  const key = selectedNames(sceneObjects)
    .map((n) => `${n}:${sceneObjects.find((o) => o.name === n).version}`)
    .join(',');
  if (loading || (!settings.live && !force && loadedKey !== null)) return;
  if (key !== loadedKey) await loadModel(key, { frame: loadedKey === null || force === 'frame' });
}

setInterval(() => poll(), POLL_MS);
document.addEventListener('visibilitychange', () => { if (!document.hidden) poll(); });

// ------------------------------------------------------------------ panel

const gui = new GUI({ title: 'MeshForge preview' });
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
  poll('frame');
}
objectCtrl.onChange(selectObject);
fModel.add(settings, 'live').name('Live update').onChange(onChange(() => {
  setStatus(settings.live ? 'live' : 'paused');
  if (settings.live) poll(true);
}));
fModel.add(settings, 'autoRotate').name('Auto-rotate').onChange(onChange(() => { controls.autoRotate = settings.autoRotate; }));
fModel.add({ frame: frameModel }, 'frame').name('Frame model  (F)');
fModel.add({ reload: () => { loadedKey = null; poll(true); } }, 'reload').name('Reload');
fModel.add({ shot: screenshot }, 'shot').name('Save screenshot');

const fView = gui.addFolder('View');
const viewCtrl = fView.add(settings, 'view', VIEW_MODES).name('Mode  (W)').onChange(onChange(applyView));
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
} }, 'reset').name('Reset settings');

for (const f of [fShadow, fGround, fAO]) f.close();

// ------------------------------------------------------------------ input, resize, loop

window.addEventListener('keydown', (e) => {
  if (e.target.closest && e.target.closest('.lil-gui')) return;
  if (e.metaKey || e.ctrlKey || e.altKey) return;
  if (e.key === 'f' || e.key === 'F') frameModel();
  if (e.key === 'w' || e.key === 'W') {
    const modes = Object.values(VIEW_MODES);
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
poll(true);
loop();
