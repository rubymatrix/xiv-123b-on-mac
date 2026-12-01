const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
// Looked up at each call, so the end-to-end tests' stand-ins for native dialogs take their place.
const pickPath = (options) => window.__TAURI__.dialog.open(options);
const ask = (text) => window.__TAURI__.dialog.ask(text);
const openUrl = (url) => window.__TAURI__.opener.openUrl(url);

// The page draws the title row. macOS keeps its own window buttons over it; elsewhere ours show.
if (/Mac/.test(navigator.platform)) document.documentElement.classList.add('mac');

const CALM = matchMedia('(prefers-reduced-motion: reduce)');

// Dialogs leave as they arrive: a short fade and sink before they close. Covers close(), the
// method="dialog" buttons and Escape.
for (const dlg of document.querySelectorAll('dialog')) {
  const close = HTMLDialogElement.prototype.close;
  dlg.close = function (value) {
    if (!this.open || this.classList.contains('leaving')) return;
    if (CALM.matches) return close.call(this, value);
    this.classList.add('leaving');
    setTimeout(() => {
      this.classList.remove('leaving');
      close.call(this, value);
    }, 180);
  };
  dlg.addEventListener('cancel', (ev) => {
    ev.preventDefault();
    dlg.close();
  });
  dlg.querySelector('form[method="dialog"]')?.addEventListener('submit', (ev) => {
    ev.preventDefault();
    dlg.close(ev.submitter?.value);
  });
}

const $ = (id) => document.getElementById(id);
let status = null;
let updating = false;
let installing = false;
// Accounts whose saved password was tried this run, so a failure isn't retried in a loop.
const autoTried = new Set();

const KEEP = {
  macos: 'Keep password in Keychain',
  windows: 'Keep password in Credential Manager',
  linux: 'Keep password in the system keyring',
};

function gb(bytes) {
  if (bytes >= 1e9) return (bytes / 1e9).toFixed(2) + ' GB';
  return (bytes / 1e6).toFixed(1) + ' MB';
}

const hasGame = (s) => !!(s.settings.game_dir && s.install?.is_install);
const selectedAccount = (s) =>
  s.settings.accounts.find((a) => a.id === s.settings.selected) || s.settings.accounts[0];

async function busy(button, label, work) {
  const text = button.textContent;
  button.disabled = true;
  button.textContent = label;
  try {
    await work();
  } finally {
    button.disabled = false;
    button.textContent = text;
  }
}

function render(s) {
  status = s;
  for (const el of document.querySelectorAll('.keep-label')) el.textContent = KEEP[s.platform] || KEEP.linux;
  $('xivboot-row').hidden = s.platform !== 'macos';
  const firstRun = installing || !hasGame(s) || !s.settings.accounts.length;
  $('first-run').hidden = !firstRun;
  $('home').hidden = firstRun;
  sizeWindow(firstRun ? 'firstRun' : 'home').catch(() => {});
  if (firstRun) renderFirstRun(s);
  else renderHome(s);
}

async function refresh(fromServer) {
  try {
    render(await invoke('get_status', { refresh: fromServer }));
  } catch (e) {
    lines({ title: String(e) });
  }
}

function autoUpdate() {
  if (status?.signed_in && status.update?.count > 0 && !status.updating && !updating) startUpdate();
}

// --- first run: the game files, then the first account -----------------------

function stepState(id, state) {
  $(id).className = state;
}

function renderFirstRun(s) {
  const game = hasGame(s);
  const account = s.settings.accounts.length > 0;
  const showGame = !game && !installing;
  const showAccount = !account && (game || installing);
  stepState('fr-step-game', game ? 'done' : 'on');
  stepState('fr-step-account', account ? 'done' : showAccount ? 'on' : '');
  stepState('fr-step-play', '');
  // The client builds while the account is set up, in the same bar as the install.
  $('fr-install').hidden = !installing && !s.building;
  $('fr-cancel').hidden = !installing;
  if (s.building && !installing && !$('fr-p-title').textContent) installLines('Building the client…');
  $('first-run').classList.toggle('step-account', showAccount);
  $('fr-game').hidden = !showGame;
  if (showAccount && $('fr-account').hidden) openAccountForm($('fr-account'));
  $('fr-account').hidden = !showAccount;
}

const IMAGE_TYPES = ['7z', 'iso', 'bin', 'cue'];

async function pickDiscImage() {
  const image = await pickPath({
    multiple: false,
    directory: false,
    title: 'Choose your disc image',
    filters: [{ name: 'Disc image', extensions: IMAGE_TYPES }],
  });
  if (image) installFromDisc(image);
}

function installLines(title, detail = '', fraction = 0) {
  $('fr-p-title').textContent = title;
  $('fr-p-detail').textContent = detail;
  $('fr-bar').style.width = Math.min(100, fraction * 100) + '%';
}

async function installFromDisc(image) {
  if (installing || updating) return;
  installing = true;
  stepsBefore = 0;
  $('setup-error').textContent = '';
  installLines('Checking your disc image…');
  render(status);
  let result;
  try {
    result = await invoke('install_from_disc', { image });
  } catch (e) {
    installing = false;
    await refresh(false);
    $('setup-error').textContent = String(e);
    return;
  }
  installing = false;
  render(result);
  autoUpdate();
}

// The bar covers the whole install: each step is its share of it, the download from the mirror
// (when there is one) the first.
let stepsBefore = 0;
const overall = (step, steps, fraction) => (step - 1 + Math.min(1, fraction ?? 0)) / steps;
const pctOf = (f) => ` \u00b7 ${Math.floor(f * 100)}%`;

listen('install-progress', (e) => {
  const p = e.payload;
  const step = p.step + stepsBefore;
  const steps = p.steps + stepsBefore;
  const f = overall(step, steps, p.fraction);
  installLines(p.label, `Step ${step} of ${steps}${pctOf(f)}`, f);
});

$('choose-image').addEventListener('click', pickDiscImage);

async function installFromMirror() {
  if (installing || updating) return;
  installing = true;
  $('setup-error').textContent = '';
  installLines('Downloading the installer\u2026');
  samples = [];
  stepsBefore = 1;
  render(status);
  let result;
  try {
    result = await invoke('install_from_mirror');
  } catch (e) {
    installing = false;
    await refresh(false);
    $('setup-error').textContent = String(e);
    return;
  }
  installing = false;
  render(result);
  autoUpdate();
}
$('download-installer').addEventListener('click', installFromMirror);

listen('mirror-progress', (e) => {
  const { done, total, steps } = e.payload;
  stepsBefore = 1;
  const rate = measure(performance.now(), done);
  const speed = rate > 1e4 ? ` \u00b7 ${(rate / 1e6).toFixed(1)} MB/s` : '';
  const f = overall(1, steps, total ? done / total : 0);
  installLines('Downloading the installer', `Step 1 of ${steps} \u00b7 ${gb(done)} of ${gb(total)}${speed}`, f);
});
$('fr-cancel').addEventListener('click', (ev) => {
  ev.preventDefault();
  installLines('Cancelling…');
  invoke('cancel_install');
});

$('use-folder').addEventListener('click', async () => {
  const dir = await pickPath({ multiple: false, directory: true, title: 'Choose your FINAL FANTASY XIV folder' });
  if (!dir) return;
  $('setup-error').textContent = '';
  try {
    const s = await invoke('save_settings', { settings: { ...status.settings, game_dir: dir } });
    render(s);
    if (!hasGame(s)) $('setup-error').textContent = 'That folder isn’t a FINAL FANTASY XIV install.';
    else autoUpdate();
  } catch (e) {
    $('setup-error').textContent = String(e);
  }
});

// Dropping the disc image on the window starts the install, while the game step shows.
window.__TAURI__.webview.getCurrentWebview().onDragDropEvent((e) => {
  const open = !$('first-run').hidden && !$('fr-game').hidden;
  $('drop').classList.toggle('over', open && (e.payload.type === 'enter' || e.payload.type === 'over'));
  if (e.payload.type !== 'drop' || !open) return;
  const image = e.payload.paths.find((p) => IMAGE_TYPES.includes(p.split('.').pop().toLowerCase()));
  if (image) installFromDisc(image);
  else $('setup-error').textContent = 'Drop your disc image: a .7z, .iso, or .bin/.cue file.';
});

// --- the account form: the first run's account step, and the Add account dialog --

const OTHER = '__other';
let signUp = false;

function serverChoice(value, title, sub, checked, kind = '') {
  const label = document.createElement('label');
  label.className = `srv ${kind}`.trim();
  const input = document.createElement('input');
  input.type = 'radio';
  input.name = 'acct-server';
  input.value = value;
  input.checked = checked;
  input.addEventListener('change', serverChanged);
  const text = document.createElement('span');
  const b = document.createElement('b');
  b.textContent = title;
  const small = document.createElement('small');
  small.className = 'muted';
  small.textContent = sub;
  text.append(b, small);
  label.append(input, text);
  return label;
}

// Rows with art of their own (style.css: .srv.art): Bahamut servers, and Hyperion by name.
const serverArt = (srv) => (srv.auth === 'bahamut' ? 'art bahamut' : srv.name === 'Hyperion' ? 'art hyperion' : '');
const serverKind = (srv) => `${srv.auth === 'bahamut' ? 'BahamutXIV' : 'Project Meteor'} \u00b7 ${srv.lobby_host}`;

// What the address fields say before a look-up: the addresses typed by hand win. A sign-in page
// under /api/v1 is a Bahamut account API.
function otherServer() {
  const addr = $('acct-address').value.trim().replace(/\/+$/, '');
  let host = addr;
  let login = '';
  if (/^https?:\/\//i.test(addr)) {
    try {
      host = new URL(addr).hostname;
      login = addr;
    } catch (_) {
      host = '';
    }
  } else if (addr) {
    host = addr.split(':')[0];
    login = `http://${addr}${addr.includes(':') ? '' : ':54993'}/account/content/ffxivlogin`;
  }
  const typed = (id) => $(id).value.trim();
  const loginUrl = typed('acct-login-url') || login;
  return {
    name: host,
    auth: /\/api\/v1\/?$/.test(loginUrl) ? 'bahamut' : 'meteor',
    login_url: loginUrl,
    lobby_host: typed('acct-lobby') || host,
    signup_url: typed('acct-signup-url') || null,
  };
}

// The server behind a typed address: asked of the address itself, unless the addresses were
// typed by hand.
async function lookUpOther() {
  if ($('acct-login-url').value.trim()) return otherServer();
  return invoke('find_server', { address: $('acct-address').value });
}

function chosenServer() {
  const value = document.querySelector('input[name="acct-server"]:checked')?.value;
  if (!value) return null;
  if (value === OTHER) return otherServer();
  return status.servers.find((x) => x.name === value) || null;
}

function setSignUp(on) {
  signUp = on;
  $('acct-signup-fields').hidden = !on;
  $('acct-to-signup').textContent = on ? 'I already have an account' : 'No account yet? Create one';
  $('acct-save').textContent = on ? 'CREATE ACCOUNT' : 'SAVE ACCOUNT';
  serverChanged();
}

function serverChanged() {
  const other = document.querySelector('input[name="acct-server"]:checked')?.value === OTHER;
  $('acct-other').hidden = !other;
  const srv = chosenServer();
  const name = srv?.name || 'the server';
  $('acct-heading').textContent = signUp ? `Create an account on ${name}` : `Sign in to ${name}`;
  const bahamut = srv?.auth === 'bahamut';
  // Bahamut accounts have no e-mail; a typed address is looked up when saved
  $('acct-email-row').hidden = bahamut;
  const canSignUp = bahamut || other || !!srv?.signup_url;
  $('acct-to-signup').parentElement.hidden = !canSignUp && !signUp;
  if (signUp && !canSignUp) setSignUp(false);
}

for (const id of ['acct-address', 'acct-signup-url']) $(id).addEventListener('input', serverChanged);

function openAccountForm(host) {
  host.append($('account-form'));
  for (const id of ['acct-user', 'acct-password', 'acct-repeat', 'acct-email', 'acct-address',
    'acct-login-url', 'acct-lobby', 'acct-signup-url']) $(id).value = '';
  $('acct-keep').checked = true;
  $('acct-error').textContent = '';
  $('acct-manual').open = false;
  const servers = status?.servers || [];
  $('acct-servers').replaceChildren(
    ...servers.map((srv, n) => serverChoice(srv.name, srv.name, serverKind(srv), n === 0, serverArt(srv))),
    serverChoice(OTHER, 'Another server', 'Type the address its website gives you', !servers.length),
  );
  setSignUp(false);
}

$('acct-to-signup').addEventListener('click', (ev) => {
  ev.preventDefault();
  setSignUp(!signUp);
});

$('account-form').addEventListener('submit', (ev) => {
  ev.preventDefault();
  const fail = (msg) => { $('acct-error').textContent = msg; };
  fail('');
  const other = document.querySelector('input[name="acct-server"]:checked')?.value === OTHER;
  if (other && !$('acct-address').value.trim()) return fail('Type the server’s address.');
  if (signUp && $('acct-password').value !== $('acct-repeat').value) return fail('The passwords don’t match.');
  busy($('acct-save'), signUp ? 'CREATING…' : 'SIGNING IN…', async () => {
    try {
      const server = other ? await lookUpOther() : chosenServer();
      if (!server || !server.lobby_host || !server.login_url) return fail('Choose a server, or type its address.');
      if (signUp && server.auth === 'bahamut') {
        const n = [...$('acct-user').value.trim()].length;
        const p = [...$('acct-password').value].length;
        if (n < 3 || n > 32) return fail('The account name must be 3 to 32 characters.');
        if (p < 8 || p > 128) return fail('The password must be 8 to 128 characters.');
      }
      const s = await invoke('add_account', {
        account: {
          label: '',
          server,
          user: $('acct-user').value,
          password: $('acct-password').value,
          save_password: $('acct-keep').checked,
          email: signUp ? $('acct-email').value : null,
        },
      });
      for (const id of ['acct-password', 'acct-repeat']) $(id).value = '';
      if ($('account-dlg').open) $('account-dlg').close();
      render(s);
      autoUpdate();
    } catch (e) {
      fail(String(e));
      waitOut(String(e), $('acct-save'));
    }
  });
});

// A server that says how long to wait before the next try: the button waits that long.
function waitOut(message, button) {
  const m = /Try again in (\d+) seconds/.exec(message);
  if (!m) return;
  let left = Number(m[1]);
  let label = null;
  // first tick after the busy label is gone, so the wait ends on the button's own label
  const tick = () => {
    label ??= button.textContent;
    if (left <= 0) {
      button.disabled = false;
      button.textContent = label;
      return;
    }
    button.disabled = true;
    button.textContent = `WAIT ${left}s`;
    left -= 1;
    setTimeout(tick, 1000);
  };
  setTimeout(tick, 0);
}

$('acct-cancel').addEventListener('click', () => $('account-dlg').close());
$('account-dlg-close').addEventListener('click', () => $('account-dlg').close());

function addAccount() {
  closeMenu();
  openAccountForm($('account-dlg-body'));
  $('account-dlg').showModal();
  $('acct-user').focus();
}

// --- home: the account switcher, sign-in, then the patcher and Play ----------

function closeMenu() {
  $('account-menu').hidden = true;
  $('account-pill').setAttribute('aria-expanded', 'false');
}

$('account-pill').addEventListener('click', (ev) => {
  ev.stopPropagation();
  const open = $('account-menu').hidden;
  $('account-menu').hidden = !open;
  $('account-pill').setAttribute('aria-expanded', String(open));
});
document.addEventListener('click', (ev) => {
  if (!$('account-menu').hidden && !$('account-menu').contains(ev.target)) closeMenu();
});

function menuRows(s, current) {
  const groups = new Map();
  for (const a of s.settings.accounts) {
    if (!groups.has(a.server.name)) groups.set(a.server.name, []);
    groups.get(a.server.name).push(a);
  }
  const out = [];
  for (const [server, accounts] of groups) {
    const head = document.createElement('div');
    head.className = 'menu-group';
    head.textContent = server;
    out.push(head);
    for (const a of accounts) {
      const row = document.createElement('button');
      row.type = 'button';
      row.className = 'menu-row' + (a.id === current.id ? ' on' : '');
      row.dataset.id = a.id;
      const name = document.createElement('span');
      name.className = 'nm';
      name.textContent = a.label;
      const sub = document.createElement('span');
      sub.className = 'sub';
      sub.textContent = a.user;
      row.append(name, sub);
      row.addEventListener('click', () => selectAccount(a.id));
      out.push(row);
    }
  }
  return out;
}

async function selectAccount(id) {
  closeMenu();
  if (id === status.settings.selected) return;
  try {
    render(await invoke('select_account', { id }));
  } catch (e) {
    $('play-error').textContent = String(e);
  }
}

function showView(id) {
  for (const v of ['signin-form', 'ready']) $(v).hidden = v !== id;
}

function renderHome(s) {
  const acct = selectedAccount(s);
  const signedIn = s.signed_in === acct.id;
  $('pill-name').textContent = acct.label;
  $('pill-server').textContent = acct.server.name;
  $('pill-dot').className = 'dot' + (signedIn ? ' ok' : '');
  $('menu-list').replaceChildren(...menuRows(s, acct));
  $('acct-name').textContent = acct.label;
  $('acct-sub').textContent = `${acct.user} on ${acct.server.name}` + (acct.save_password ? ' · password saved' : '');
  $('sign-out').hidden = $('sign-out-sep').hidden = !signedIn;

  if (!signedIn) {
    if (acct.save_password && !autoTried.has(acct.id)) {
      autoTried.add(acct.id);
      return signInSaved();
    }
    if ($('signin-form').hidden) {
      $('signin-error').textContent = '';
      $('remember').checked = false;
    }
    showView('signin-form');
    $('password').focus();
    return;
  }
  showView('ready');
  if (s.updating || updating) return; // progress events own the panel meanwhile
  if (s.building) {
    if (!$('status-line').textContent.startsWith('Building') && !buildSeen) {
      lines({ title: 'Building the client…', bar: 0 });
    }
    return setAction(null, 'BUILDING…', false);
  }

  const inst = s.install;
  const no = (title) => (lines({ title, bar: 0 }), setAction(null, 'PLAY', false));
  // A fresh disc install has no ffxivgame.exe yet: the update brings it.
  if (s.update && s.update.count > 0) {
    lines({
      title: 'An update is required.',
      time: `${s.update.count} patch${s.update.count > 1 ? 'es' : ''} to install`,
      bytes: gb(s.update.bytes),
      bar: 0,
      cls: 'warn',
    });
    return setAction('update', 'UPDATE');
  }
  if (s.manifest_error) {
    if (!inst.has_game_exe) return no('Could not reach the patch server to install the game.');
    // The patch server is unreachable: say so, but still let them play what they have.
    lines({ title: 'Could not check for updates.', time: s.manifest_error, bar: 0, cls: 'warn' });
    return setAction('play', 'PLAY');
  }
  if (!inst.has_game_exe) return no('ffxivgame.exe is missing from the game folder.');
  lines({ title: 'The game is up to date.', time: 'Ready to play.', bar: 1, cls: 'ok' });
  setAction('play', 'PLAY');
}

// The saved password signs in by itself; a failure falls back to the form.
async function signInSaved() {
  showView('ready');
  $('pill-dot').className = 'dot busy';
  lines({ title: 'Signing in…', bar: 0 });
  setAction(null, 'PLAY', false);
  try {
    render(await invoke('sign_in', { password: null, savePassword: false }));
    autoUpdate();
  } catch (e) {
    showView('signin-form');
    $('signin-error').textContent = String(e);
    $('password').focus();
  }
}

$('signin-form').addEventListener('submit', (ev) => {
  ev.preventDefault();
  $('signin-error').textContent = '';
  busy($('signin'), 'SIGNING IN…', async () => {
    try {
      render(await invoke('sign_in', {
        password: $('password').value,
        savePassword: $('remember').checked,
      }));
      $('password').value = '';
      autoUpdate();
    } catch (e) {
      $('signin-error').textContent = String(e);
      waitOut(String(e), $('signin'));
    }
  });
});

$('menu-add').addEventListener('click', addAccount);

function editAccount() {
  closeMenu();
  const acct = selectedAccount(status);
  $('e-what').textContent = `${acct.user} on ${acct.server.name}`;
  $('e-label').value = acct.label;
  $('e-keep').checked = acct.save_password;
  $('e-password').value = '';
  $('edit-error').textContent = '';
  $('edit-dlg').showModal();
}
$('menu-edit').addEventListener('click', editAccount);
$('edit-account').addEventListener('click', (ev) => {
  ev.preventDefault();
  editAccount();
});

$('e-save').addEventListener('click', async (ev) => {
  ev.preventDefault();
  try {
    render(await invoke('edit_account', {
      id: selectedAccount(status).id,
      label: $('e-label').value,
      savePassword: $('e-keep').checked,
      password: $('e-password').value || null,
    }));
    $('edit-dlg').close();
  } catch (e) {
    $('edit-error').textContent = String(e);
  }
});

$('e-remove').addEventListener('click', async () => {
  const acct = selectedAccount(status);
  if (!(await ask(`Remove ${acct.label}? Its saved password is deleted too.`))) return;
  try {
    autoTried.delete(acct.id);
    render(await invoke('remove_account', { id: acct.id }));
    $('edit-dlg').close();
  } catch (e) {
    $('edit-error').textContent = String(e);
  }
});

$('sign-out').addEventListener('click', async (ev) => {
  ev.preventDefault();
  if (updating) return;
  try {
    // Signing out means typing the password next time, even when one is saved.
    autoTried.add(status.signed_in);
    render(await invoke('sign_out'));
  } catch (e) {
    $('play-error').textContent = String(e);
  }
});

// What the big button does: 'update', 'cancel', 'play', or nothing (disabled).
let action = null;

function setAction(kind, label, enabled = true) {
  action = kind;
  $('action').textContent = label;
  $('action').disabled = !enabled;
}

function lines({ title = '', time = '', speed = '', bytes = '', bar = null, cls = '' }) {
  const set = (id, text) => { $(id).textContent = text; $(id).title = text; };
  set('status-line', title);
  $('status-line').className = 'st-title ' + cls;
  set('time-line', time);
  set('speed-line', speed);
  set('bytes-line', bytes);
  if (bar !== null) $('bar').style.width = Math.min(100, bar * 100) + '%';
}

// Download speed over the last 15 seconds. A running average would sink toward zero while bytes
// stop moving (installing, or checking a patch already on disk) and blow up the time left.
let samples = [];
const WINDOW_MS = 15000;

function measure(now, bytes) {
  const last = samples[samples.length - 1];
  // A patch found already downloaded jumps the count in one step: start the window over.
  if (last && bytes - last[1] > 64e6) samples = [];
  samples.push([now, bytes]);
  while (samples.length > 2 && now - samples[0][0] > WINDOW_MS) samples.shift();
  const [t0, b0] = samples[0];
  return now - t0 >= 3000 ? ((bytes - b0) * 1000) / (now - t0) : 0;
}

function remaining(sec) {
  if (!Number.isFinite(sec) || sec <= 0) return 'calculating\u2026';
  if (sec < 90) return 'less than 2 minutes';
  if (sec < 3600) return `approximately ${Math.round(sec / 60)} minutes`;
  const h = Math.floor(sec / 3600);
  const m = Math.round((sec % 3600) / 60);
  return `approximately ${h} hour${h > 1 ? 's' : ''}${m ? ` ${m} min` : ''}`;
}

function onProgress(p) {
  const rate = measure(performance.now(), p.downloaded_bytes);

  if (p.downloading) {
    lines({
      title: `Downloading ${p.downloading}`,
      // Under 10 KB/s is a stall or a pause, not a speed worth projecting from.
      time: `Time remaining: ${remaining(rate > 1e4 ? (p.total_bytes - p.downloaded_bytes) / rate : NaN)}`,
      speed: rate > 0 ? `Download speed: ${(rate / 1e6).toFixed(2)} MB/s` : 'Download speed: \u2014',
      bytes: `${gb(p.downloaded_bytes)} / ${gb(p.total_bytes)}`,
      bar: p.total_bytes ? p.downloaded_bytes / p.total_bytes : 0,
    });
  } else {
    // Everything is downloaded: the bar follows the install.
    const done = p.count ? (p.applied + (p.applying ? p.apply_fraction : 0)) / p.count : 0;
    lines({
      title: p.applying ? `Installing ${p.applying}` : 'Finishing…',
      time: `Patch ${Math.min(p.applied + 1, p.count)} of ${p.count}`,
      bytes: `${Math.floor(done * 100)}%`,
      bar: done,
    });
  }
}

async function startUpdate() {
  updating = true;
  samples = [];
  $('play-error').textContent = '';
  setAction('cancel', 'CANCEL');
  lines({ title: 'Starting the update…', bar: 0 });
  try {
    await invoke('start_update');
  } catch (e) {
    updating = false;
    await refresh(false);
    $('play-error').textContent = String(e);
  }
}

$('action').addEventListener('click', async () => {
  $('play-error').textContent = '';
  if (action === 'update') return startUpdate();
  if (action === 'cancel') {
    setAction(null, 'CANCELLING…', false);
    return invoke('cancel_update');
  }
  if (action === 'play') {
    setAction(null, 'STARTING…', false);
    try {
      // The launcher hides while the game runs and comes back when it quits.
      await invoke('play');
      setAction(null, 'GAME RUNNING', false);
    } catch (e) {
      $('play-error').textContent = String(e);
      setAction('play', 'PLAY');
    }
  }
});

listen('game-exited', () => refresh(false));
// A client update that failed: the client already built started instead.
listen('client-fallback', (e) => { $('play-error').textContent = e.payload; });

// The launcher's own client being built: in the background once the game is patched, or before
// Play. Shown on the home panel, and in the first run's bar while the account is set up.
let buildSeen = false;
listen('client-progress', (e) => {
  const p = e.payload;
  const f = overall(p.step, p.steps, p.fraction);
  buildSeen = true;
  lines({ title: p.label, time: `Step ${p.step} of ${p.steps}${pctOf(f)}`, bytes: p.detail, bar: f });
  if (!installing) installLines(p.label, `Step ${p.step} of ${p.steps}${pctOf(f)}`, f);
  if (status && !status.building) render({ ...status, building: true });
});
listen('client-built', async (e) => {
  buildSeen = false;
  await refresh(false);
  if (!e.payload.ok) $('play-error').textContent = e.payload.error;
});
listen('launcher-update-progress', (e) => { $('launcher-update-link').textContent = e.payload; });

async function checkLauncherUpdate() {
  try {
    const version = await invoke('launcher_update');
    if (!version) return;
    $('launcher-update-link').textContent = `Launcher ${version} is available: update now`;
    $('launcher-update').hidden = false;
  } catch (_) {
    // GitHub unreachable: try again next start
  }
}

$('launcher-update-link').addEventListener('click', async (ev) => {
  ev.preventDefault();
  try {
    await invoke('install_launcher_update');
  } catch (e) {
    $('launcher-update-link').textContent = String(e);
  }
});
listen('update-progress', (e) => { if (updating) onProgress(e.payload); });
listen('update-finished', async (e) => {
  updating = false;
  await refresh(false);
  if (!e.payload.ok) $('play-error').textContent = e.payload.error;
});

// --- news ------------------------------------------------------------------

// Shelved for now: the key art takes the news column.
const SHOW_NEWS = false;

let slide = 0;
let slideTimer = null;

function showSlide(i) {
  const slides = [...$('slides').children];
  if (!slides.length) return;
  slide = (i + slides.length) % slides.length;
  slides.forEach((el, n) => el.classList.toggle('on', n === slide));
  [...$('dots').children].forEach((el, n) => el.classList.toggle('on', n === slide));
  clearInterval(slideTimer);
  if (slides.length > 1) slideTimer = setInterval(() => showSlide(slide + 1), 7000);
}

function linkTo(el, link) {
  if (!link) return;
  el.dataset.link = link;
  el.addEventListener('click', () => openUrl(link));
}

function renderNews(news) {
  const banners = news?.banners || [];
  $('slides').replaceChildren(...banners.map((b) => {
    const el = document.createElement('div');
    el.className = 'slide';
    const img = document.createElement('img');
    img.src = b.image;
    img.alt = b.title || '';
    const cap = document.createElement('div');
    cap.className = 'caption';
    cap.textContent = b.title || '';
    el.append(img, cap);
    linkTo(el, b.link);
    return el;
  }));
  $('dots').replaceChildren(...banners.map((_, n) => {
    const d = document.createElement('button');
    d.setAttribute('aria-label', `Banner ${n + 1}`);
    d.addEventListener('click', () => showSlide(n));
    return d;
  }));
  $('carousel').hidden = !banners.length;
  $('prev').hidden = $('next').hidden = banners.length < 2;
  showSlide(0);

  const items = news?.items || [];
  $('headlines').replaceChildren(...items.map((it) => {
    const li = document.createElement('li');
    const date = document.createElement('span');
    date.className = 'date';
    date.textContent = it.date;
    const title = document.createElement('span');
    title.className = 'title';
    if (it.category) {
      const tag = document.createElement('span');
      tag.className = 'tag';
      tag.textContent = `[${it.category}]`;
      title.append(tag);
    }
    title.append(it.title);
    li.append(date, title);
    linkTo(li, it.link);
    return li;
  }));
  $('headlines').parentElement.hidden = !items.length;
  $('news-empty').hidden = !!(items.length || banners.length);
}

async function loadNews() {
  if (!SHOW_NEWS) return;
  $('news').hidden = false;
  try {
    renderNews(await invoke('get_news'));
  } catch (e) {
    renderNews(null);
    $('news-empty').textContent = 'News is unavailable right now.';
  }
}

$('prev').addEventListener('click', () => showSlide(slide - 1));
$('next').addEventListener('click', () => showSlide(slide + 1));

// --- settings -------------------------------------------------------------

async function openSettings() {
  closeMenu();
  const s = status.settings;
  $('s-game-dir').value = s.game_dir || '';
  $('s-cache-dir').value = s.patch_cache_dir || '';
  $('s-keep').checked = !!s.keep_patches;
  $('s-xivboot').value = s.xivboot || '';
  $('s-verbose').checked = !!s.verbose_logging;
  await fillRenderers(s.renderer);
  $('settings-error').textContent = '';
  const game = await loadGameCfg();
  for (const b of document.querySelectorAll('#g-tabs [data-tab]')) {
    if (b.dataset.tab !== 'launcher') b.disabled = !game;
  }
  $('settings').showModal();
  showTab('launcher');
  document.activeElement?.blur();
}
$('open-settings').addEventListener('click', openSettings);

// The graphics back ends this platform offers; one it can't build here is shown, greyed out,
// with what it needs.
let renderers = null;
async function fillRenderers(chosen) {
  renderers ??= await invoke('renderers').catch(() => ({ list: [], default: null }));
  const sel = $('s-renderer');
  sel.replaceChildren(...renderers.list.map((r) => {
    const o = new Option(r.note ? `${r.name}: ${r.note}` : r.name, r.id);
    o.disabled = !r.available;
    return o;
  }));
  const usable = renderers.list.find((r) => r.available && r.id === chosen);
  sel.value = usable ? chosen : renderers.default;
}
// Not one of config.sys's settings: keep it from marking the game's settings changed.
for (const ev of ['input', 'change']) $('s-renderer').addEventListener(ev, (e) => e.stopPropagation());
$('fr-settings').addEventListener('click', (ev) => {
  ev.preventDefault();
  openSettings();
});

for (const btn of document.querySelectorAll('[data-pick]')) {
  btn.addEventListener('click', async () => {
    const path = await pickPath({ directory: !!btn.dataset.dir, multiple: false });
    if (path) $(btn.dataset.pick).value = path;
  });
}

$('s-save').addEventListener('click', async (ev) => {
  ev.preventDefault();
  const opt = (v) => (v.trim() ? v.trim() : null);
  const settings = {
    ...status.settings,
    game_dir: opt($('s-game-dir').value),
    patch_cache_dir: opt($('s-cache-dir').value),
    keep_patches: $('s-keep').checked,
    xivboot: opt($('s-xivboot').value),
    verbose_logging: $('s-verbose').checked,
    renderer: $('s-renderer').value && $('s-renderer').value !== renderers?.default ? $('s-renderer').value : null,
  };
  $('settings-error').textContent = $('gamecfg-error').textContent = '';
  const gameChanged = gameDirty;
  if (gameChanged) {
    try {
      gameCfg = await invoke('save_game_settings', { config: readGameCfg() });
      gameDirty = false;
    } catch (e) {
      $('gamecfg-error').textContent = String(e.message || e);
      return;
    }
  }
  try {
    render(await invoke('save_settings', { settings }));
    $('settings').close();
    if (gameChanged) toast('Game settings saved. They apply the next time the game starts.', 'ok');
    autoUpdate();
    loadNews();
  } catch (e) {
    $('settings-error').textContent = String(e);
  }
});

// --- game settings: what ffxivconfig.exe edits ----------------------------

// Common window sizes; the display's own size and the saved one are added.
const WINDOW_SIZES = [
  [1024, 768], [1152, 864], [1280, 720], [1280, 768], [1280, 800], [1280, 960],
  [1280, 1024], [1360, 768], [1366, 768], [1440, 900], [1600, 900], [1600, 1200],
  [1680, 1050], [1920, 1080], [1920, 1200], [2048, 1152], [2560, 1080], [2560, 1440],
  [2560, 1600], [3440, 1440], [3840, 1600], [3840, 2160],
];

// The game's 24 pad functions, in its own order. The names are ffxivconfig's.
const PAD_GROUPS = [
  ['Target/Menu Navigation', ['Up', 'Down', 'Left', 'Right']],
  ['Movement', ['Forward', 'Back', 'Left', 'Right']],
  ['Camera', ['Up', 'Down', 'Left', 'Right']],
  ['Other', ['Micro Menu', 'Cancel', 'Select/Confirm', 'Main Menu', 'Auto-run',
    'Open Macros (Ctrl)', 'Target Lock', 'Passive/Active Mode', 'Open Macros (Alt)',
    'Change View', 'Display Map', 'View Status Effects']],
];
const XINPUT_PRESET = [0x22, 0x23, 0x20, 0x21, 0x26, 0x27, 0x24, 0x25, 0x2a, 0x2b, 0x28, 0x29,
  0x09, 0x07, 0x06, 0x08, 0x04, 0x2d, 0x02, 0x05, 0x2f, 0x03, 0x00, 0x01];

// Pad inputs as the game numbers an XInput pad: buttons, then a -/+ pair per axis.
const PAD_INPUTS = (() => {
  const list = [[-1, '(none)']];
  ['Start', 'Back', 'Left Stick (press)', 'Right Stick (press)', 'LB', 'RB', 'A', 'B', 'X', 'Y']
    .forEach((n, i) => list.push([i, n]));
  [['D-pad', 'Left', 'Right'], ['D-pad', 'Up', 'Down'], ['Left Stick', 'Left', 'Right'],
    ['Left Stick', 'Up', 'Down'], ['Right Stick', 'Left', 'Right'], ['Right Stick', 'Up', 'Down']]
    .forEach(([what, minus, plus], i) => {
      list.push([32 + 2 * i, `${what} ${minus}`], [33 + 2 * i, `${what} ${plus}`]);
    });
  list.push([45, 'LT'], [47, 'RT']);
  return list;
})();

let gameCfg = null;
// Set when a game setting changes, so Save writes config.sys only then.
let gameDirty = false;

function cfgGet(cfg, key) {
  return key.split('.').reduce((o, k) => o[k], cfg);
}
function cfgSet(cfg, key, value) {
  const keys = key.split('.');
  const last = keys.pop();
  keys.reduce((o, k) => o[k], cfg)[last] = value;
}

function fillSizes(cfg) {
  const sizes = WINDOW_SIZES.map((s) => s.join('x'));
  const screen = `${window.screen.width}x${window.screen.height}`;
  const current = `${cfg.width}x${cfg.height}`;
  for (const s of [screen, current]) if (!sizes.includes(s)) sizes.push(s);
  sizes.sort((a, b) => {
    const [aw, ah] = a.split('x').map(Number);
    const [bw, bh] = b.split('x').map(Number);
    return aw - bw || ah - bh;
  });
  const sel = $('g-size');
  sel.replaceChildren();
  for (const s of sizes) {
    sel.append(new Option(s.replace('x', ' × ') + (s === screen ? '  (this display)' : ''), s));
  }
  sel.append(new Option('Other…', 'other'));
  sel.value = current;
  $('g-custom-size').hidden = true;
}
$('g-size').addEventListener('change', () => {
  const v = $('g-size').value;
  $('g-custom-size').hidden = v !== 'other';
  if (v === 'other') return;
  const [w, h] = v.split('x');
  document.querySelector('#gamecfg [data-key="width"]').value = w;
  document.querySelector('#gamecfg [data-key="height"]').value = h;
});

function fillPad(map) {
  const host = $('g-pad');
  host.replaceChildren();
  let slot = 0;
  for (const [group, names] of PAD_GROUPS) {
    const box = document.createElement('div');
    box.className = 'g-pad-group';
    const h = document.createElement('h4');
    h.textContent = group;
    box.append(h);
    for (const name of names) {
      const label = document.createElement('label');
      label.className = 'g-pad-row';
      const span = document.createElement('span');
      span.textContent = name;
      const sel = document.createElement('select');
      sel.dataset.slot = slot;
      for (const [v, n] of PAD_INPUTS) sel.append(new Option(n, v));
      const known = PAD_INPUTS.some(([v]) => v === map[slot]);
      if (!known) sel.append(new Option(`Input ${map[slot]}`, map[slot]));
      sel.value = String(map[slot]);
      label.append(span, sel);
      box.append(label);
      slot++;
    }
    host.append(box);
  }
}

function showGameCfg(gs) {
  const cfg = gs.config;
  for (const el of document.querySelectorAll('#gamecfg [data-key]')) {
    const v = cfgGet(cfg, el.dataset.key);
    if (el.type === 'checkbox') el.checked = !!v;
    else if (el.dataset.type === 'bool') el.value = v ? '1' : '0';
    else el.value = String(v);
  }
  fillSizes(cfg);
  fillPad(cfg.pad.map);
  const msaa = document.querySelector('#gamecfg [data-key="msaa"]');
  msaa.disabled = gs.recomp;
  $('g-msaa-note').textContent = gs.recomp ? '(not in this client yet)' : '';
  $('g-font-note').textContent = gs.recomp ?
    'This client draws the game’s own font. Windows fonts are used only by ffxivgame.exe on Windows.' :
    'Warning: Windows system fonts may show some in-game text wrongly.';
  for (const el of document.querySelectorAll('[data-tab="font"] input, [data-tab="font"] select')) {
    el.disabled = gs.recomp;
  }
  $('g-pad-note').textContent = gs.config.pad.has_device ?
    'Which pad input drives each of the game’s functions.' :
    'No gamepad is chosen yet. Pick the device in ffxivconfig.exe once; the buttons can be set here.';
  $('gamecfg-error').textContent = '';
  $('g-status').textContent = gs.exists ? 'Read when the game starts.' : 'Not saved yet: the defaults.';
  $('g-status').title = gs.folder;
}

function readGameCfg() {
  const cfg = structuredClone(gameCfg.config);
  for (const el of document.querySelectorAll('#gamecfg [data-key]')) {
    let v;
    if (el.type === 'checkbox') v = el.checked;
    else if (el.dataset.type === 'bool') v = el.value === '1';
    else if (el.dataset.type === 'int') v = Number(el.value);
    else v = el.value;
    if (el.dataset.type === 'int' && !Number.isInteger(v)) {
      throw new Error(`${el.closest('label').firstChild.textContent.trim()}: enter a whole number`);
    }
    cfgSet(cfg, el.dataset.key, v);
  }
  cfg.pad.map = [...document.querySelectorAll('#g-pad select')]
    .sort((a, b) => a.dataset.slot - b.dataset.slot)
    .map((s) => Number(s.value));
  return cfg;
}

function showTab(name) {
  for (const b of document.querySelectorAll('#g-tabs [data-tab]')) {
    b.setAttribute('aria-selected', String(b.dataset.tab === name));
  }
  for (const t of document.querySelectorAll('.g-tab')) t.hidden = t.dataset.tab !== name;
  $('g-status').hidden = $('g-defaults').hidden = name === 'launcher';
  const on = document.querySelector(`#g-tabs [data-tab="${name}"]`);
  const ind = $('nav-ind');
  ind.style.translate = `0 ${on.offsetTop}px`;
  ind.style.height = `${on.offsetHeight}px`;
  $('settings-form').querySelector('.settings-pane').scrollTop = 0;
}
for (const b of document.querySelectorAll('#g-tabs [data-tab]')) {
  b.addEventListener('click', () => showTab(b.dataset.tab));
}

// The game's settings, read when Settings opens. False when they can't be read.
async function loadGameCfg() {
  gameDirty = false;
  $('gamecfg-error').textContent = '';
  try {
    gameCfg = await invoke('get_game_settings');
  } catch (e) {
    toast(e);
    return false;
  }
  // No file yet: start from a window that fits this display, as the client's first start does.
  if (!gameCfg.exists) {
    let w = Math.floor((window.screen.availWidth * 9) / 10);
    const h = Math.floor((window.screen.availHeight * 9) / 10);
    if (w * 9 > h * 16) w = Math.floor((h * 16) / 9);
    w &= ~7;
    if (w >= 1024) Object.assign(gameCfg.config, { width: w, height: Math.floor((w * 9) / 16) });
  }
  showGameCfg(gameCfg);
  return true;
}
for (const ev of ['input', 'change']) $('gamecfg').addEventListener(ev, () => { gameDirty = true; });

$('g-pad-xinput').addEventListener('click', () => {
  fillPad(XINPUT_PRESET);
  gameDirty = true;
});
$('g-pad-clear').addEventListener('click', () => {
  fillPad(XINPUT_PRESET.map(() => -1));
  gameDirty = true;
});
$('g-defaults').addEventListener('click', async () => {
  if (!(await ask('Reset all settings to default?'))) return;
  const pad = gameCfg.config.pad;
  const defaults = {
    ...gameCfg.config,
    upnp: 0, port: 55296, adapter: 0, fullscreen: false, width: 1280, height: 720,
    general_quality: 7, background_quality: 4, msaa: 0, shadow: 2, ambient_occlusion: false,
    depth_of_field: false, disable_cutscene_effects: false, texture_quality: 0,
    texture_filter: 0, fps_limit: 0, disable_sound: false, sound_in_background: false,
    hardware_cursor: true, use_system_font: false, font_name: 'MS UI Gothic', font_quality: 2,
    font_thickness: 1, screenshot_dir: '',
    pad: { ...pad, background: false, dead_zone: 2, map: XINPUT_PRESET },
  };
  showGameCfg({ ...gameCfg, exists: true, config: defaults });
  gameDirty = true;
});

// --- toasts -----------------------------------------------------------------

const TOAST_ICONS = {
  error: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 7.5v5.5M12 16.5h.01"/></svg>',
  ok: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" aria-hidden="true"><path d="M5 12l5 5 9-10"/></svg>',
};
let lastToast = { text: '', at: 0 };

function dismiss(el) {
  if (el.classList.contains('leaving')) return;
  el.classList.add('leaving');
  setTimeout(() => {
    el.remove();
    if (!$('toasts').children.length) $('toasts').hidePopover?.();
  }, 230);
}

// A message in the corner: errors stay 10 s with a way to the log, notices 5 s.
function toast(text, kind = 'error') {
  text = String(text).trim();
  if (!text) return;
  const now = Date.now();
  if (text === lastToast.text && now - lastToast.at < 1500) return;
  lastToast = { text, at: now };
  const host = $('toasts');
  const el = document.createElement('div');
  el.className = `toast is-${kind}`;
  el.setAttribute('role', kind === 'error' ? 'alert' : 'status');
  el.innerHTML = TOAST_ICONS[kind] || '';
  const msg = document.createElement('div');
  msg.className = 'msg';
  msg.textContent = text;
  const x = document.createElement('button');
  x.className = 'x';
  x.setAttribute('aria-label', 'Dismiss');
  x.textContent = '\u00d7';
  x.addEventListener('click', () => dismiss(el));
  el.append(msg, x);
  if (kind === 'error') {
    const acts = document.createElement('div');
    acts.className = 'acts';
    const log = document.createElement('a');
    log.href = '#';
    log.textContent = 'Open the log';
    log.addEventListener('click', (ev) => {
      ev.preventDefault();
      invoke('open_logs').catch(() => {});
    });
    acts.append(log);
    el.append(acts);
  }
  while (host.children.length >= 3) host.firstElementChild.remove();
  host.append(el);
  // shown again each time, so it sits above a dialog opened since
  host.hidePopover?.();
  host.showPopover?.();
  setTimeout(() => dismiss(el), kind === 'error' ? 10000 : 5000);
}

// Every error the window writes (the .error elements) goes out as a toast.
const errorWatch = new MutationObserver((changes) => {
  for (const c of changes) {
    const el = c.target.nodeType === 1 ? c.target : c.target.parentElement;
    if (el?.classList.contains('error') && el.textContent.trim()) toast(el.textContent);
  }
});
for (const el of document.querySelectorAll('.error')) {
  errorWatch.observe(el, { childList: true, characterData: true, subtree: true });
}

for (const link of document.querySelectorAll('.open-logs')) {
  link.addEventListener('click', (ev) => {
    ev.preventDefault();
    invoke('open_logs').catch(() => {});
  });
}

window.__TAURI__.app?.getVersion?.().then((v) => {
  $('fr-version').textContent = $('home-version').textContent = `ver. ${v}`;
}, () => {});

for (const btn of document.querySelectorAll('[data-win]')) {
  btn.addEventListener('click', () => {
    const win = window.__TAURI__.window.getCurrentWindow();
    (btn.dataset.win === 'close' ? win.close() : win.minimize()).catch(() => {});
  });
}

for (const link of document.querySelectorAll('a[data-url]')) {
  link.addEventListener('click', (ev) => {
    ev.preventDefault();
    openUrl(link.dataset.url).catch(() => {});
  });
}

// First run gets a 4:3 window for its steps; home is 16:9.
const WIDTH = 1024;
const HEIGHT = { firstRun: 768, home: 576 };
let windowHeight = 0;

async function sizeWindow(view) {
  const h = HEIGHT[view];
  if (h === windowHeight) return;
  windowHeight = h;
  const { getCurrentWindow, LogicalSize } = window.__TAURI__.window;
  await getCurrentWindow().setSize(new LogicalSize(WIDTH, h));
}

refresh(true);
loadNews();
checkLauncherUpdate();
