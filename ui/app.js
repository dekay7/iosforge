(() => {
  const TOKEN = document.querySelector('meta[name="iosforge-token"]').content;

  const state = {
    view: 'overview',
    appState: null,
    project: null,
    doctor: null,
    signing: null,
    sim: null,
    activeJob: null,
    eventSource: null,
    consoleOpen: false,
    screenshotUrl: null,
  };

  const $ = (id) => document.getElementById(id);

  function esc(str) {
    return String(str ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  function toast(msg) {
    const el = $('toast');
    el.textContent = msg;
    el.classList.add('show');
    clearTimeout(toast._t);
    toast._t = setTimeout(() => el.classList.remove('show'), 2800);
  }

  async function api(path, opts = {}) {
    const headers = Object.assign({}, opts.headers || {});
    if (opts.method && opts.method !== 'GET') {
      headers['X-IOSForge-Token'] = TOKEN;
      headers['Content-Type'] = 'application/json';
    }
    const res = await fetch(path, { ...opts, headers });
    if (res.status === 401) location.href = '/login';
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(data.error || `Request failed (${res.status})`);
    return data;
  }

  function setConsoleOpen(open) {
    state.consoleOpen = open;
    $('consoleDrawer').classList.toggle('open', open);
    if (open) {
      const body = $('consoleBody');
      body.scrollTop = body.scrollHeight;
    }
  }

  function appendConsole(line) {
    const body = $('consoleBody');
    body.textContent += (body.textContent ? '\n' : '') + line;
    body.scrollTop = body.scrollHeight;
  }

  function updateToolbarJob() {
    const job = state.activeJob;
    const running = job && job.status === 'running';
    $('tbStop').style.display = running ? 'inline-flex' : 'none';
    ['tbCheck', 'tbBuild', 'tbSimTest'].forEach((id) => {
      $(id).disabled = running || !state.appState?.active_project;
    });

    const pill = $('activityPill');
    if (job) {
      pill.classList.add('visible');
      $('activitySpinner').style.display = running ? 'inline-block' : 'none';
      $('activityText').textContent = running
        ? job.label
        : `${job.label} (${job.status})`;
    } else {
      pill.classList.remove('visible');
    }
  }

  function attachJobStream(job) {
    if (state.eventSource) {
      state.eventSource.close();
      state.eventSource = null;
    }
    state.activeJob = job;
    $('consoleTitle').textContent = job.label;
    $('consoleBody').textContent = '';
    setConsoleOpen(true);
    updateToolbarJob();

    const es = new EventSource(`/api/jobs/${job.id}/stream`);
    state.eventSource = es;
    es.onmessage = (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.type === 'line') {
        appendConsole(msg.text);
      } else if (msg.type === 'done') {
        state.activeJob = { ...state.activeJob, status: msg.status, exit_code: msg.exit_code };
        es.close();
        state.eventSource = null;
        updateToolbarJob();
        if (job.action === 'update') {
          $('updateBtn').disabled = false;
          if (msg.status === 'passed') return waitForRestart();
        }
        refreshAll();
      }
    };
    es.onerror = () => {
      es.close();
      state.eventSource = null;
    };
  }

  async function startJob(action, extra = {}) {
    try {
      const job = await api('/api/jobs', {
        method: 'POST',
        body: JSON.stringify({ action, ...extra }),
      });
      attachJobStream(job);
      return true;
    } catch (e) {
      toast(e.message);
      return false;
    }
  }

  async function checkForUpdate() {
    const u = await api('/api/update').catch(() => null);
    $('updateNotice').style.display = u?.available ? '' : 'none';
    if (!u?.available) return;
    $('updateText').textContent = `iosforge ${u.latest} is available. You have ${u.current}. ${u.blocked}`.trim();
    $('updateNotes').href = u.notes_url;
    $('updateBtn').style.display = u.blocked ? 'none' : '';
  }

  // Restarting ends the session, so the first answer from the new server leads to the sign-in page.
  async function waitForRestart() {
    state.restarting = true;
    $('updateBtn').style.display = 'none';
    $('updateText').textContent = 'Updated. Restarting iosforge. You will need to sign in again.';
    for (let i = 0; i < 60; i++) {
      await new Promise((r) => setTimeout(r, 1000));
      const res = await fetch('/api/state').catch(() => null);
      if (res?.status === 401) return location.assign('/login');
    }
    $('updateText').textContent = 'Updated. Restart iosforge on its machine to finish.';
  }

  function refreshAll() {
    return loadAll().catch((e) => {
      if (!state.restarting) toast(e.message);
    });
  }

  async function loadAll() {
    const [appState, project, doctor, signing, sim] = await Promise.all([
      api('/api/state'),
      api('/api/project'),
      api('/api/doctor'),
      api('/api/signing/status'),
      api('/api/sim/status'),
    ]);
    state.appState = appState;
    state.project = project;
    state.doctor = doctor;
    state.signing = signing;
    state.sim = sim;

    if (appState.current_job && appState.current_job.status === 'running' && !state.eventSource) {
      attachJobStream(appState.current_job);
    } else if (!state.activeJob && appState.current_job) {
      state.activeJob = appState.current_job;
    }

    renderChrome();
    renderView();
  }

  function renderChrome() {
    const s = state.appState;
    if (!s) return;
    $('versionLabel').textContent = `v${s.version}`;
    const host = s.host || {};
    $('hostLabel').textContent = host.is_wsl
      ? 'WSL 2'
      : host.distro_id
        ? `${host.distro_id} ${host.distro_version || ''}`.trim()
        : (host.os_name || 'host');

    const sel = $('projectSelect');
    sel.innerHTML = '';
    if (!s.projects.length) {
      const opt = document.createElement('option');
      opt.value = '';
      opt.textContent = 'No project';
      sel.appendChild(opt);
    } else {
      for (const p of s.projects) {
        const opt = document.createElement('option');
        opt.value = p.path;
        opt.textContent = p.name;
        if (p.path === s.active_project) opt.selected = true;
        sel.appendChild(opt);
      }
    }

    // Sidebar status dots
    const docChecks = state.doctor?.checks || [];
    const envMissing = docChecks.some((c) => c.status === 'missing');
    const envWarn = docChecks.some((c) => c.status === 'warn');
    $('envBadge').className = 'nav-badge ' + (envMissing ? 'err' : envWarn ? 'warn' : '');

    const sec = state.signing?.secrets || [];
    const secReady = sec.length > 0 && sec.every((x) => x.ready);
    $('releaseBadge').className = 'nav-badge ' + (secReady ? 'ok' : '');

    updateToolbarJob();
  }

  function stageStatusHtml(stage) {
    if (!stage) return '<span class="status muted"><span class="dot"></span>Not run</span>';
    const cls = { passed: 'passed', cancelled: 'pending' }[stage.status] || 'failed';
    const label = { passed: 'Passed', cancelled: 'Stopped' }[stage.status] || 'Failed';
    return `<span class="status"><span class="dot ${cls}"></span>${label} (${stage.duration_s}s)</span>`;
  }

  function renderView() {
    const titles = {
      overview: 'Overview',
      simulator: 'Simulator',
      release: 'Release',
      environment: 'Environment',
    };
    $('viewTitle').textContent = titles[state.view] || 'Overview';
    document.querySelectorAll('.nav-item').forEach((el) => {
      el.classList.toggle('active', el.dataset.view === state.view);
    });

    const root = $('viewContainer');
    if (state.view === 'overview') root.innerHTML = renderOverview();
    else if (state.view === 'simulator') root.innerHTML = renderSimulator();
    else if (state.view === 'release') root.innerHTML = renderRelease();
    else if (state.view === 'environment') root.innerHTML = renderEnvironment();

    bindViewEvents();
  }

  function renderOverview() {
    const data = state.project;
    if (!data || !data.project) {
      return `
        <div class="empty">
          <h3>No iOS project selected</h3>
          <p>Create a new iOS project or adopt an existing repository to get started.</p>
          <button class="btn btn-primary" data-open-sheet="project">New or Adopt Project</button>
        </div>
      `;
    }
    const p = data.project;
    const g = data.git || {};
    const stages = data.stages || {};
    const adoptBanner = !data.configured ? `
      <div class="notice">
        <span>Auto-detected from <span class="mono">project.yml</span>. Save an <span class="mono">iosforge.toml</span> to customize checks, simulator tests, and deploys.</span>
        <button class="btn btn-sm" id="quickAdoptBtn">Adopt Project</button>
      </div>
    ` : '';

    const branchesHtml = (data.branches || []).length
      ? data.branches.map((b) => `
          <div class="row">
            <div class="row-main">
              <div class="row-title"><span class="mono">${esc(b.branch)}</span></div>
              <div class="row-sub mono">${esc(b.sha)}</div>
            </div>
            <div class="row-right">
              <span class="status"><span class="dot ${esc(b.status)}"></span>${b.status === 'skip' ? 'no tests' : esc(b.status)}</span>
            </div>
          </div>
        `).join('')
      : `<div class="row"><div class="row-sub">No git branches found.</div></div>`;

    return `
      ${adoptBanner}
      <div>
        <div class="section-label">Project</div>
        <div class="group">
          <div class="row">
            <div class="row-main">
              <div class="row-title">${esc(p.name)}</div>
              <div class="row-sub mono">${esc(p.bundle_id)} in ${esc(p.root)}</div>
            </div>
            <div class="row-right">
              ${g.is_git ? `
                <span class="status">
                  <span class="dot ${g.clean ? 'ready' : 'warn'}"></span>
                  <span class="mono">${esc(g.branch)} @ ${esc(g.sha)}</span>
                  ${g.clean ? '' : `(${g.dirty_count} changed)`}
                </span>
              ` : ''}
            </div>
          </div>
        </div>
      </div>

      <div>
        <div class="section-label">Pipeline</div>
        <div class="group">
          <div class="row">
            <div class="row-main">
              <div class="row-title">Check</div>
              <div class="row-sub">${p.swift_packages.length ? esc(p.swift_packages.join(', ')) : 'Pure-Swift packages & guards'}</div>
            </div>
            <div class="row-right">
              ${stageStatusHtml(stages.check)}
              <button class="btn btn-sm" data-job="check">Run</button>
            </div>
          </div>

          <div class="row">
            <div class="row-main">
              <div class="row-title">Build</div>
              <div class="row-sub">Scheme <span class="mono">${esc(p.scheme)}</span> with XcodeGen and ${p.watch_scheme ? 'the Watch build tools' : 'xtool'}</div>
            </div>
            <div class="row-right">
              ${stageStatusHtml(stages.build)}
              <button class="btn btn-sm" data-job="build" data-target="simulator">Simulator</button>
              <button class="btn btn-sm" data-job="build" data-target="device">Device</button>
            </div>
          </div>

          <div class="row">
            <div class="row-main">
              <div class="row-title">Simulator Tests</div>
              <div class="row-sub">Device <span class="mono">${esc(p.device_name)}</span> running ${p.test_bundles.length ? esc(p.test_bundles.join(', ')) : 'XCTest'}</div>
            </div>
            <div class="row-right">
              ${stageStatusHtml(stages.sim)}
              <button class="btn btn-sm" data-job="sim_test">Run</button>
            </div>
          </div>

          ${p.watch_scheme ? `
          <div class="row">
            <div class="row-main">
              <div class="row-title">Apple Watch</div>
              <div class="row-sub"><span class="mono">${esc(p.watch_app)}</span> on <span class="mono">${esc(p.watch_device_name)}</span>, paired with the iPhone</div>
            </div>
            <div class="row-right">
              ${stageStatusHtml(stages.watch)}
              <button class="btn btn-sm" data-job="build" data-target="watch-device">Build</button>
              <button class="btn btn-sm" data-job="sim_test_watch">Test</button>
            </div>
          </div>` : ''}

          <div class="row">
            <div class="row-main">
              <div class="row-title">TestFlight</div>
              <div class="row-sub">GitHub macOS runner via <span class="mono">${esc(p.workflow)}</span></div>
            </div>
            <div class="row-right">
              ${stageStatusHtml(stages.deploy)}
              <button class="btn btn-sm" data-nav="release">Open Release</button>
            </div>
          </div>
        </div>
      </div>

      <div>
        <div class="section-label">Local Branches</div>
        <div class="group">
          ${branchesHtml}
          <div class="row">
            <div class="row-sub">Automatically test new local commits in the background.</div>
            <div class="row-right">
              <button class="btn btn-sm" data-job="watch_run">Test Branches</button>
              <button class="btn btn-sm" data-job="watch_install">Enable Timer</button>
            </div>
          </div>
        </div>
      </div>
    `;
  }

  function renderSimulator() {
    const sim = state.sim || {};
    const p = state.project?.project;
    const deviceName = p?.device_name || 'iosforge-iphone';

    const screenContent = state.screenshotUrl
      ? `<img src="${esc(state.screenshotUrl)}" alt="Simulated iPhone" />`
      : `<div>${sim.installed ? 'Boot the simulator and capture a screenshot, or open the interactive Hub.' : 'x86Sim is not installed yet.'}</div>`;

    return `
      <div class="sim-grid">
        <div style="display:flex;flex-direction:column;gap:20px;">
          <div>
            <div class="section-label">Device</div>
            <div class="group">
              <div class="row">
                <div class="row-main">
                  <div class="row-title">${esc(deviceName)}</div>
                  <div class="row-sub">${sim.devices?.length ? `${sim.devices.length} simulated device(s) available` : 'No simulated device configured'}</div>
                </div>
                <div class="row-right">
                  ${sim.installed ? `
                    <button class="btn btn-sm" data-job="sim_start">Boot</button>
                    <button class="btn btn-sm" data-job="sim_stop">Stop</button>
                  ` : `
                    <button class="btn btn-sm btn-primary" data-job="sim_setup">Setup Simulator</button>
                  `}
                </div>
              </div>
              <div class="row">
                <div class="row-main">
                  <div class="row-title">Interactive Hub</div>
                  <div class="row-sub mono">${esc(sim.hub_url || 'http://127.0.0.1:7380')}</div>
                </div>
                <div class="row-right">
                  <span class="status"><span class="dot ${sim.hub_running ? 'ready' : ''}"></span>${sim.hub_running ? 'Running' : 'Stopped'}</span>
                  ${sim.hub_running && !['localhost', '127.0.0.1'].includes(location.hostname)
                    ? `<span class="muted">On another device, run <span class="mono">ssh -L 7380:127.0.0.1:7380 you@${esc(location.hostname)}</span> and open localhost:7380</span>`
                    : sim.hub_running
                    ? `<a class="btn btn-sm btn-primary" href="${esc(sim.hub_url)}" target="_blank" rel="noopener">Open Hub</a>`
                    : `<button class="btn btn-sm" data-job="sim_hub">Start Hub</button>`}
                </div>
              </div>
            </div>
          </div>

          <div>
            <div class="section-label">XCTest Suite</div>
            <div class="group">
              <div class="row">
                <div class="row-main" style="flex:1;">
                  <div class="row-title">Filter (optional)</div>
                  <div class="row-sub">Class or Class/testMethod</div>
                </div>
                <div class="row-right" style="width:210px;">
                  <input class="input mono" id="onlyTestingInput" placeholder="All tests" />
                </div>
              </div>
              <div class="row">
                <div class="row-sub">Builds simulator app with embedded tests and runs inside x86Sim.</div>
                <div class="row-right">
                  <button class="btn btn-sm btn-primary" id="runFilteredTestsBtn">Run XCTest</button>
                </div>
              </div>
            </div>
          </div>
        </div>

        <div class="phone-frame">
          <div class="phone-screen" id="phoneScreen">${screenContent}</div>
          <button class="btn btn-sm" id="captureScreenshotBtn" style="width:100%;justify-content:center;">Capture Screenshot</button>
        </div>
      </div>
    `;
  }

  function renderRelease() {
    const sig = state.signing || {};
    const p = state.project?.project;
    const g = state.project?.git || {};
    const secrets = sig.secrets || [];
    const allReady = secrets.length > 0 && secrets.every((s) => s.ready);

    const secretRows = secrets.map((s) => `
      <div class="row">
        <div class="row-main"><div class="row-title mono">${esc(s.name)}</div></div>
        <div class="row-right">
          <span class="status"><span class="dot ${s.ready ? 'ready' : 'missing'}"></span>${s.ready ? 'Set' : 'Missing'}</span>
        </div>
      </div>
    `).join('');

    return `
      <div class="notice">
        <span>Signed Release archives upload to TestFlight from GitHub's macOS runner. Requires a $99/year Apple Developer Program membership.</span>
      </div>

      <div>
        <div class="section-label">Signing &amp; GitHub Secrets</div>
        <div class="group">
          <div class="row">
            <div class="row-main">
              <div class="row-title">Local Private Key</div>
              <div class="row-sub mono">${esc(sig.local_key_path || '~/.config/iosforge-signing')}</div>
            </div>
            <div class="row-right">
              <span class="status"><span class="dot ${sig.local_key ? 'ready' : 'missing'}"></span>${sig.local_key ? 'Present' : 'Not created'}</span>
            </div>
          </div>
          ${secretRows}
          <div class="row">
            <div class="row-sub">${sig.gh_error ? esc(sig.gh_error) : 'Generate once and reuse across every deploy.'}</div>
            <div class="row-right">
              <button class="btn btn-sm" data-open-sheet="cert-request">Request Cert</button>
              <button class="btn btn-sm" data-open-sheet="cert-store">Store .cer</button>
              <button class="btn btn-sm" data-open-sheet="asc">ASC Key</button>
            </div>
          </div>
        </div>
      </div>

      <div>
        <div class="section-label">Deploy</div>
        <div class="group">
          <div class="row">
            <div class="row-main">
              <div class="row-title">Target Branch</div>
              <div class="row-sub">${p ? `Branch <span class="mono">${esc(p.main_branch)}</span> using <span class="mono">${esc(p.workflow)}</span>` : 'No project selected'}</div>
            </div>
            <div class="row-right">
              ${g.is_git ? `<span class="status"><span class="dot ${g.clean ? 'ready' : 'warn'}"></span>${g.clean ? 'Clean tree' : `${g.dirty_count} uncommitted`}</span>` : ''}
            </div>
          </div>
          <div class="row">
            <div class="row-sub">Secret-leak guard blocks signing files, private keys, and .env files, including deleted ones still in unpushed commits.</div>
            <div class="row-right">
              <button class="btn btn-sm" data-job="deploy_dry_run">Dry Run</button>
              <button class="btn btn-sm" data-job="deploy_snapshot">Verify on macOS CI</button>
              <button class="btn btn-sm btn-primary" data-open-sheet="confirm-deploy" ${!p ? 'disabled' : ''}>Ship to TestFlight</button>
            </div>
          </div>
        </div>
      </div>
    `;
  }

  function renderEnvironment() {
    const checks = state.doctor?.checks || [];
    const rows = checks.map((c) => {
      let actionBtn = '';
      if (c.status !== 'ready') {
        if (['Swift', 'XcodeGen', 'xtool'].includes(c.name)) {
          actionBtn = `<button class="btn btn-sm" data-job="setup">Install</button>`;
        } else if (c.name === 'Xcode SDK') {
          actionBtn = `<button class="btn btn-sm" data-open-sheet="xcode">Install .xip</button>`;
        } else if (['Simulator (x86Sim)', 'Simulated devices'].includes(c.name)) {
          actionBtn = `<button class="btn btn-sm" data-job="sim_setup">Setup</button>`;
        }
      }
      return `
        <div class="row">
          <div class="row-main">
            <div class="row-title">${esc(c.name)}</div>
            <div class="row-sub">${esc(c.detail)}${c.hint && c.status !== 'ready' ? `. ${esc(c.hint)}` : ''}</div>
          </div>
          <div class="row-right">
            <span class="status"><span class="dot ${esc(c.status)}"></span>${c.status === 'ready' ? 'Ready' : c.status === 'warn' ? 'Note' : 'Missing'}</span>
            ${actionBtn}
          </div>
        </div>
      `;
    }).join('');

    return `
      <div>
        <div class="section-label">System &amp; Toolchain</div>
        <div class="group">${rows}</div>
      </div>
      <div style="display:flex;justify-content:flex-end;gap:8px;">
        <button class="btn" id="recheckDoctorBtn">Re-check</button>
        <button class="btn" data-open-sheet="xcode">Install Xcode .xip</button>
        <button class="btn btn-primary" data-job="setup">Install Toolchain</button>
      </div>
    `;
  }

  function openSheet(kind) {
    const box = $('sheetContent');
    if (kind === 'project') {
      box.innerHTML = `
        <div class="sheet-head">Add Project</div>
        <div class="sheet-body">
          <div class="segmented" id="projModeSeg">
            <button class="active" data-mode="init">New iOS App</button>
            <button data-mode="adopt">Adopt Existing Repo</button>
          </div>
          <div class="field">
            <label>Directory path</label>
            <input class="input mono" id="shPath" placeholder="/home/user/projects/MyApp" />
          </div>
          <div id="initOnlyFields" style="display:flex;flex-direction:column;gap:12px;">
            <div class="field">
              <label>App name</label>
              <input class="input" id="shName" placeholder="MyApp" />
            </div>
            <div class="field">
              <label>Bundle identifier</label>
              <input class="input mono" id="shBundle" placeholder="com.example.myapp" />
            </div>
          </div>
          <div class="field">
            <label>Apple Team ID (optional, 10 chars)</label>
            <input class="input mono" id="shTeam" placeholder="ABCDE12345" />
          </div>
        </div>
        <div class="sheet-foot">
          <button class="btn" data-close-sheet>Cancel</button>
          <button class="btn btn-primary" id="shProjectSubmit">Create Project</button>
        </div>
      `;
      let mode = 'init';
      box.querySelectorAll('#projModeSeg button').forEach((b) => {
        b.onclick = () => {
          mode = b.dataset.mode;
          box.querySelectorAll('#projModeSeg button').forEach((x) => x.classList.toggle('active', x === b));
          $('initOnlyFields').style.display = mode === 'init' ? 'flex' : 'none';
          $('shProjectSubmit').textContent = mode === 'init' ? 'Create Project' : 'Adopt Project';
        };
      });
      $('shProjectSubmit').onclick = async () => {
        try {
          if (mode === 'init') {
            await api('/api/project/init', {
              method: 'POST',
              body: JSON.stringify({
                path: $('shPath').value,
                name: $('shName').value,
                bundle_id: $('shBundle').value,
                team_id: $('shTeam').value,
              }),
            });
            toast('Project created');
          } else {
            await api('/api/project/adopt', {
              method: 'POST',
              body: JSON.stringify({
                path: $('shPath').value,
                team_id: $('shTeam').value,
                with_workflows: true,
              }),
            });
            toast('Project adopted');
          }
          closeSheet();
          refreshAll();
        } catch (e) {
          toast(e.message);
        }
      };
    } else if (kind === 'xcode') {
      box.innerHTML = `
        <div class="sheet-head">Install Xcode SDK</div>
        <div class="sheet-body">
          <div class="row-sub" style="white-space:normal;">
            Download Xcode (.xip) from developer.apple.com/download/all/ and enter its path below.
          </div>
          <div class="field">
            <label>Path to Xcode.xip</label>
            <input class="input mono" id="shXcodePath" placeholder="~/Downloads/Xcode_27.xip" />
          </div>
        </div>
        <div class="sheet-foot">
          <button class="btn" data-close-sheet>Cancel</button>
          <button class="btn btn-primary" id="shXcodeSubmit">Install SDK</button>
        </div>
      `;
      $('shXcodeSubmit').onclick = () => {
        const p = $('shXcodePath').value.trim();
        if (!p) return toast('Enter the path to Xcode.xip');
        closeSheet();
        startJob('setup_xcode', { xcode_path: p });
      };
    } else if (kind === 'cert-request') {
      box.innerHTML = `
        <div class="sheet-head">Request Apple Development Certificate</div>
        <div class="sheet-body">
          <div class="row-sub" style="white-space:normal;">
            Creates a local 2048-bit RSA private key (never committed to git) and a CSR to upload at developer.apple.com.
          </div>
          <div class="field">
            <label>Common Name (optional)</label>
            <input class="input" id="shCn" placeholder="${esc(state.project?.project?.signing_cn || 'App CI')}" />
          </div>
        </div>
        <div class="sheet-foot">
          <button class="btn" data-close-sheet>Cancel</button>
          <button class="btn btn-primary" id="shReqSubmit">Generate Key &amp; CSR</button>
        </div>
      `;
      $('shReqSubmit').onclick = async () => {
        try {
          const res = await api('/api/signing/request', {
            method: 'POST',
            body: JSON.stringify({ cn: $('shCn').value }),
          });
          closeSheet();
          toast(`CSR created: ${res.csr_path}`);
          refreshAll();
        } catch (e) {
          toast(e.message);
        }
      };
    } else if (kind === 'cert-store') {
      box.innerHTML = `
        <div class="sheet-head">Store Apple Certificate (.cer)</div>
        <div class="sheet-body">
          <div class="row-sub" style="white-space:normal;">
            Verifies the downloaded .cer matches your local key, wraps it in a .p12, and uploads DEV_CERT_P12_BASE64 and DEV_CERT_PASSWORD to GitHub Secrets.
          </div>
          <div class="field">
            <label>Path to development.cer</label>
            <input class="input mono" id="shCerPath" placeholder="~/Downloads/development.cer" />
          </div>
        </div>
        <div class="sheet-foot">
          <button class="btn" data-close-sheet>Cancel</button>
          <button class="btn btn-primary" id="shCerSubmit">Upload to GitHub</button>
        </div>
      `;
      $('shCerSubmit').onclick = async () => {
        try {
          await api('/api/signing/store', {
            method: 'POST',
            body: JSON.stringify({ cer_path: $('shCerPath').value }),
          });
          closeSheet();
          toast('Certificate secrets stored on GitHub');
          refreshAll();
        } catch (e) {
          toast(e.message);
        }
      };
    } else if (kind === 'asc') {
      box.innerHTML = `
        <div class="sheet-head">App Store Connect API Key</div>
        <div class="sheet-body">
          <div class="field">
            <label>Key ID</label>
            <input class="input mono" id="shKeyId" placeholder="ABC1234567" />
          </div>
          <div class="field">
            <label>Issuer ID</label>
            <input class="input mono" id="shIssuerId" placeholder="00000000-0000-0000-0000-000000000000" />
          </div>
          <div class="field">
            <label>Path to AuthKey .p8 file</label>
            <input class="input mono" id="shP8Path" placeholder="~/Downloads/AuthKey_ABC1234567.p8" />
          </div>
        </div>
        <div class="sheet-foot">
          <button class="btn" data-close-sheet>Cancel</button>
          <button class="btn btn-primary" id="shAscSubmit">Upload Secrets</button>
        </div>
      `;
      $('shAscSubmit').onclick = async () => {
        try {
          await api('/api/signing/asc', {
            method: 'POST',
            body: JSON.stringify({
              key_id: $('shKeyId').value,
              issuer_id: $('shIssuerId').value,
              p8_path: $('shP8Path').value,
            }),
          });
          closeSheet();
          toast('App Store Connect secrets stored on GitHub');
          refreshAll();
        } catch (e) {
          toast(e.message);
        }
      };
    } else if (kind === 'confirm-deploy') {
      const g = state.project?.git || {};
      const p = state.project?.project || {};
      box.innerHTML = `
        <div class="sheet-head">Ship to TestFlight</div>
        <div class="sheet-body">
          <div class="row-sub" style="white-space:normal;">
            This pushes <span class="mono">${esc(g.sha || 'HEAD')}</span> to <span class="mono">origin/${esc(p.main_branch || 'main')}</span> and triggers <span class="mono">${esc(p.workflow || 'deploy.yml')}</span> on a GitHub macOS runner.
          </div>
          ${!g.clean ? `<div class="notice">Working tree has uncommitted changes. Commit or stash them first.</div>` : ''}
        </div>
        <div class="sheet-foot">
          <button class="btn" data-close-sheet>Cancel</button>
          <button class="btn btn-primary" id="shDeployGo" ${!g.clean ? 'disabled' : ''}>Push &amp; Upload</button>
        </div>
      `;
      $('shDeployGo').onclick = () => {
        closeSheet();
        startJob('deploy_main');
      };
    }

    box.querySelectorAll('[data-close-sheet]').forEach((b) => { b.onclick = closeSheet; });
    $('sheetBackdrop').classList.add('open');
  }

  function closeSheet() {
    $('sheetBackdrop').classList.remove('open');
  }

  function bindViewEvents() {
    document.querySelectorAll('[data-job]').forEach((btn) => {
      btn.onclick = () => {
        const extra = {};
        if (btn.dataset.target) extra.target = btn.dataset.target;
        startJob(btn.dataset.job, extra);
      };
    });
    document.querySelectorAll('[data-nav]').forEach((btn) => {
      btn.onclick = () => {
        state.view = btn.dataset.nav;
        renderView();
      };
    });
    document.querySelectorAll('[data-open-sheet]').forEach((btn) => {
      btn.onclick = () => openSheet(btn.dataset.openSheet);
    });

    const quickAdopt = $('quickAdoptBtn');
    if (quickAdopt) {
      quickAdopt.onclick = async () => {
        try {
          await api('/api/project/adopt', {
            method: 'POST',
            body: JSON.stringify({ path: state.appState.active_project, with_workflows: false }),
          });
          toast('Created iosforge.toml');
          refreshAll();
        } catch (e) {
          toast(e.message);
        }
      };
    }

    const runFiltered = $('runFilteredTestsBtn');
    if (runFiltered) {
      runFiltered.onclick = () => {
        startJob('sim_test', { only_testing: $('onlyTestingInput').value.trim() });
      };
    }

    const capBtn = $('captureScreenshotBtn');
    if (capBtn) {
      capBtn.onclick = async () => {
        const url = `/api/sim/screenshot?capture=1&t=${Date.now()}`;
        const res = await fetch(url);
        if (!res.ok) {
          toast('Simulator is not booted (boot it first to capture a screenshot).');
          return;
        }
        state.screenshotUrl = url;
        renderView();
      };
    }

    const recheck = $('recheckDoctorBtn');
    if (recheck) {
      recheck.onclick = () => {
        refreshAll().then(() => toast('Environment refreshed'));
      };
    }
  }

  // Global bindings
  document.querySelectorAll('.nav-item').forEach((btn) => {
    btn.onclick = () => {
      state.view = btn.dataset.view;
      renderView();
    };
  });

  $('projectSelect').onchange = async (e) => {
    if (!e.target.value) return;
    try {
      await api('/api/project/select', {
        method: 'POST',
        body: JSON.stringify({ path: e.target.value }),
      });
      await refreshAll();
    } catch (err) {
      toast(err.message);
    }
  };

  $('newProjectBtn').onclick = () => openSheet('project');
  $('updateBtn').onclick = async () => {
    $('updateBtn').disabled = true;
    if (!(await startJob('update'))) $('updateBtn').disabled = false;
  };
  checkForUpdate();
  setInterval(checkForUpdate, 6 * 60 * 60 * 1000);

  $('tbCheck').onclick = () => startJob('check');
  $('tbBuild').onclick = () => startJob('build', { target: 'simulator' });
  $('tbSimTest').onclick = () => startJob('sim_test');
  $('tbStop').onclick = async () => {
    if (!state.activeJob) return;
    try {
      await api(`/api/jobs/${state.activeJob.id}/cancel`, { method: 'POST', body: '{}' });
    } catch (e) {
      toast(e.message);
    }
  };
  $('tbConsole').onclick = () => setConsoleOpen(!state.consoleOpen);
  $('consoleClear').onclick = () => { $('consoleBody').textContent = ''; };
  $('consoleClose').onclick = () => setConsoleOpen(false);
  $('sheetBackdrop').onclick = (e) => { if (e.target === $('sheetBackdrop')) closeSheet(); };

  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') closeSheet();
    if (e.altKey && e.key === '1') { state.view = 'overview'; renderView(); }
    if (e.altKey && e.key === '2') { state.view = 'simulator'; renderView(); }
    if (e.altKey && e.key === '3') { state.view = 'release'; renderView(); }
    if (e.altKey && e.key === '4') { state.view = 'environment'; renderView(); }
    if (e.altKey && e.key.toLowerCase() === 'j') { setConsoleOpen(!state.consoleOpen); }
  });

  refreshAll().catch((e) => toast(e.message));
})();
