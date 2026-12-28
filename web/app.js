(function () {
  'use strict';

  const state = {
    files: [],
    selected: new Set(),
    converting: false,
    paused: false,
    lastClicked: -1,
  };

  const els = {};
  let toastTimer = null;
  let initialized = false;

  const ids = [
    'app', 'fileRows', 'fileCount', 'selectAll', 'emptyHint',
    'addFilesBtn', 'addFolderBtn', 'removeBtn', 'clearBtn',
    'outputDir', 'browseBtn', 'formatSelect',
    'progressStatus', 'progressPercent', 'progressFill',
    'startBtn', 'pauseBtn', 'stopBtn',
    'openFolderCheck', 'onTopCheck',
    'supportModal', 'supportLink', 'closeSupportBtn',
    'githubLink', 'bilibiliLink', 'toast',
  ];

  function cacheElements() {
    ids.forEach((id) => {
      els[id] = document.getElementById(id);
    });
  }

  function toast(message, kind) {
    if (!message) return;
    const el = els.toast;
    el.textContent = message;
    el.className = 'toast show' + (kind === 'error' ? ' error' : '');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      el.className = 'toast';
    }, 2400);
  }

  function statusInfo(file) {
    switch (file.status) {
      case 'converting':
        return { cls: 'converting', text: '转换中' };
      case 'success':
        return { cls: 'success', text: '成功' };
      case 'error':
        return { cls: 'error', text: '失败' };
      default:
        return { cls: '', text: '等待' };
    }
  }

  function updateActionButtons() {
    const busy = state.converting;
    const count = state.files.length;

    els.addFilesBtn.disabled = busy;
    els.addFolderBtn.disabled = busy;
    els.removeBtn.disabled = busy || state.selected.size === 0;
    els.clearBtn.disabled = busy || count === 0;
    els.browseBtn.disabled = busy;
    els.formatSelect.disabled = busy;
    els.startBtn.disabled = busy || count === 0;
    els.pauseBtn.disabled = !busy;
    els.stopBtn.disabled = !busy;
    els.selectAll.disabled = busy || count === 0;
  }

  function renderRows() {
    const tbody = els.fileRows;
    tbody.textContent = '';
    const fragment = document.createDocumentFragment();

    state.files.forEach((file, index) => {
      const tr = document.createElement('tr');
      tr.dataset.index = String(index);
      tr.dataset.path = file.path;
      tr.title = file.status === 'error' && file.message ? file.message : file.path;
      if (state.selected.has(file.path)) tr.classList.add('selected');
      if (file.status === 'converting') tr.classList.add('current');

      const tdCheck = document.createElement('td');
      tdCheck.className = 'col-check';
      const checkbox = document.createElement('input');
      checkbox.type = 'checkbox';
      checkbox.checked = state.selected.has(file.path);
      checkbox.addEventListener('click', (event) => event.stopPropagation());
      checkbox.addEventListener('change', () => {
        toggleSelected(file.path, checkbox.checked);
      });
      tdCheck.appendChild(checkbox);

      const tdName = document.createElement('td');
      tdName.className = 'col-name';
      tdName.textContent = file.name;

      const tdSize = document.createElement('td');
      tdSize.className = 'col-size';
      tdSize.textContent = file.size_text;

      const tdExt = document.createElement('td');
      tdExt.className = 'col-ext';
      tdExt.textContent = file.ext;

      const tdStatus = document.createElement('td');
      tdStatus.className = 'col-status';
      const chip = document.createElement('span');
      const info = statusInfo(file);
      chip.className = 'status' + (info.cls ? ' ' + info.cls : '');
      chip.textContent = info.text;
      tdStatus.appendChild(chip);

      tr.append(tdCheck, tdName, tdSize, tdExt, tdStatus);
      tr.addEventListener('click', (event) => onRowClick(event, index));
      fragment.appendChild(tr);
    });

    tbody.appendChild(fragment);
    els.emptyHint.classList.toggle('hidden', state.files.length > 0);
    els.fileCount.textContent = `${state.files.length} 个文件`;
    els.selectAll.checked =
      state.files.length > 0 && state.files.every((file) => state.selected.has(file.path));
    updateActionButtons();
  }

  function onRowClick(event, index) {
    const file = state.files[index];
    if (!file) return;

    if (event.shiftKey && state.lastClicked >= 0) {
      const start = Math.min(state.lastClicked, index);
      const end = Math.max(state.lastClicked, index);
      for (let i = start; i <= end; i += 1) {
        state.selected.add(state.files[i].path);
      }
    } else if (event.ctrlKey || event.metaKey) {
      if (state.selected.has(file.path)) {
        state.selected.delete(file.path);
      } else {
        state.selected.add(file.path);
      }
    } else {
      state.selected.clear();
      state.selected.add(file.path);
    }

    state.lastClicked = index;
    renderRows();
  }

  function toggleSelected(path, checked) {
    if (checked) {
      state.selected.add(path);
    } else {
      state.selected.delete(path);
    }
    renderRows();
  }

  function applyFiles(files) {
    const previous = new Map(state.files.map((file) => [file.path, file]));
    state.files = (files || []).map((file) => {
      const prev = previous.get(file.path);
      return {
        path: file.path,
        name: file.name,
        size: file.size,
        size_text: file.size_text,
        ext: file.ext,
        status: prev ? prev.status : 'waiting',
        message: prev ? prev.message : '',
      };
    });

    const valid = new Set(state.files.map((file) => file.path));
    Array.from(state.selected).forEach((path) => {
      if (!valid.has(path)) state.selected.delete(path);
    });

    renderRows();
  }

  function updateStatus(index, status, message) {
    const file = state.files[index];
    if (!file) return;

    file.status = status;
    file.message = message || '';

    const row = els.fileRows.querySelector(`tr[data-index="${index}"]`);
    if (!row) return;

    row.classList.toggle('current', status === 'converting');
    row.title = status === 'error' && file.message ? file.message : file.path;

    const chip = row.querySelector('.status');
    if (chip) {
      const info = statusInfo(file);
      chip.className = 'status' + (info.cls ? ' ' + info.cls : '');
      chip.textContent = info.text;
    }

    if (status === 'converting') {
      row.scrollIntoView({ block: 'nearest' });
    }
  }

  function setProgress(percent, text) {
    const value = Math.max(0, Math.min(100, Number(percent) || 0));
    els.progressFill.style.width = value + '%';
    els.progressPercent.textContent = Math.round(value) + '%';
    if (text !== undefined) {
      els.progressStatus.textContent = text;
    }
  }

  function setConverting(value) {
    state.converting = !!value;
    if (!state.converting) {
      state.paused = false;
    }
    els.pauseBtn.textContent = state.paused ? '继续' : '暂停';
    updateActionButtons();
  }

  async function addFiles() {
    const result = await window.pywebview.api.add_files_dialog();
    if (!result) return;
    if (result.error) {
      toast(result.error, 'error');
      return;
    }
    applyFiles(result.files);
    toast(result.added > 0 ? `已添加 ${result.added} 个文件` : '没有新增文件');
  }

  async function addFolder() {
    const result = await window.pywebview.api.add_folder_dialog();
    if (!result) return;
    if (result.error) {
      toast(result.error, 'error');
      return;
    }
    applyFiles(result.files);
    toast(result.added > 0 ? `已添加 ${result.added} 个文件` : '文件夹中没有可转换的文件');
  }

  async function removeSelected() {
    if (state.selected.size === 0) return;
    const result = await window.pywebview.api.remove_files(Array.from(state.selected));
    if (result && result.error) {
      toast(result.error, 'error');
      return;
    }
    state.selected.clear();
    applyFiles(result ? result.files : []);
  }

  async function clearAll() {
    const result = await window.pywebview.api.clear_files();
    if (result && result.error) {
      toast(result.error, 'error');
      return;
    }
    state.selected.clear();
    applyFiles(result ? result.files : []);
  }

  async function browseOutputDir() {
    const result = await window.pywebview.api.browse_output_dir();
    if (result && result.output_dir) {
      els.outputDir.value = result.output_dir;
      els.outputDir.title = result.output_dir;
    }
  }

  async function startConversion() {
    const result = await window.pywebview.api.start_conversion(els.formatSelect.value);
    if (!result || !result.ok) {
      toast((result && result.error) || '无法开始转换', 'error');
      return;
    }

    state.files.forEach((file) => {
      file.status = 'waiting';
      file.message = '';
    });
    state.selected.clear();
    renderRows();
    setConverting(true);
    setProgress(0, '准备转换…');
  }

  async function togglePause() {
    const result = await window.pywebview.api.toggle_pause();
    state.paused = !!(result && result.paused);
    els.pauseBtn.textContent = state.paused ? '继续' : '暂停';
    els.progressStatus.textContent = state.paused ? '已暂停' : '转换中…';
  }

  async function stopConversion() {
    const result = await window.pywebview.api.stop_conversion();
    if (result && result.stopped) {
      els.progressStatus.textContent = '正在停止…';
      els.stopBtn.disabled = true;
      els.pauseBtn.disabled = true;
    }
  }

  function bindUI() {
    els.addFilesBtn.addEventListener('click', addFiles);
    els.addFolderBtn.addEventListener('click', addFolder);
    els.removeBtn.addEventListener('click', removeSelected);
    els.clearBtn.addEventListener('click', clearAll);
    els.browseBtn.addEventListener('click', browseOutputDir);
    els.startBtn.addEventListener('click', startConversion);
    els.pauseBtn.addEventListener('click', togglePause);
    els.stopBtn.addEventListener('click', stopConversion);

    els.selectAll.addEventListener('change', () => {
      state.selected.clear();
      if (els.selectAll.checked) {
        state.files.forEach((file) => state.selected.add(file.path));
      }
      renderRows();
    });

    els.formatSelect.addEventListener('change', () => {
      window.pywebview.api.set_format(els.formatSelect.value);
    });

    els.openFolderCheck.addEventListener('change', () => {
      window.pywebview.api.set_open_folder(els.openFolderCheck.checked);
    });

    els.onTopCheck.addEventListener('change', () => {
      window.pywebview.api.set_on_top(els.onTopCheck.checked);
    });

    els.githubLink.addEventListener('click', (event) => {
      event.preventDefault();
      window.pywebview.api.open_url('github');
    });

    els.bilibiliLink.addEventListener('click', (event) => {
      event.preventDefault();
      window.pywebview.api.open_url('bilibili');
    });

    els.supportLink.addEventListener('click', (event) => {
      event.preventDefault();
      els.supportModal.classList.add('show');
    });

    els.closeSupportBtn.addEventListener('click', () => {
      els.supportModal.classList.remove('show');
    });

    els.supportModal.addEventListener('click', (event) => {
      if (event.target === els.supportModal) {
        els.supportModal.classList.remove('show');
      }
    });

    document.addEventListener('keydown', (event) => {
      if (event.key === 'Escape') {
        els.supportModal.classList.remove('show');
      }
    });
  }

  function bindDragVisual() {
    let depth = 0;

    document.addEventListener('dragenter', (event) => {
      event.preventDefault();
      depth += 1;
      els.app.classList.add('dragging');
    });

    document.addEventListener('dragleave', (event) => {
      event.preventDefault();
      depth = Math.max(0, depth - 1);
      if (depth === 0) {
        els.app.classList.remove('dragging');
      }
    });

    document.addEventListener('dragover', (event) => {
      event.preventDefault();
    });

    document.addEventListener('drop', () => {
      depth = 0;
      els.app.classList.remove('dragging');
    });
  }

  window.appEvent = function (payload) {
    if (!payload || !payload.type) return;
    const data = payload.data || {};

    switch (payload.type) {
      case 'files-updated':
        applyFiles(data.files);
        break;
      case 'toast':
        toast(data.message, data.kind);
        break;
      case 'file-start':
        updateStatus(data.index, 'converting', '');
        els.progressStatus.textContent = `正在转换：${data.name}`;
        break;
      case 'file-progress':
        setProgress(data.overall);
        break;
      case 'file-done':
        updateStatus(data.index, data.success ? 'success' : 'error', data.message);
        break;
      case 'progress':
        setProgress(data.percent);
        break;
      case 'done': {
        setConverting(false);
        setProgress(0, '等待开始…');
        els.pauseBtn.textContent = '暂停';
        if (data.stopped) {
          toast(`转换已停止：成功 ${data.success} 个，失败 ${data.fail} 个`, 'error');
        } else if (data.fail > 0) {
          toast(`转换完成：成功 ${data.success} 个，失败 ${data.fail} 个`, 'error');
        } else {
          toast(`转换完成：成功 ${data.success} 个`);
        }
        break;
      }
      default:
        break;
    }
  };

  function applyState(snapshot) {
    if (!snapshot) return;

    applyFiles(snapshot.files);
    els.formatSelect.value = (snapshot.format || 'MP3').toUpperCase();
    els.outputDir.value = snapshot.output_dir || '';
    els.outputDir.title = snapshot.output_dir || '';
    els.openFolderCheck.checked = !!snapshot.open_folder;
    setConverting(!!snapshot.converting);

    if (snapshot.converting) {
      els.progressStatus.textContent = '转换中…';
    }
  }

  async function init() {
    if (initialized) return;
    initialized = true;

    cacheElements();
    bindUI();
    bindDragVisual();

    try {
      const snapshot = await window.pywebview.api.get_state();
      applyState(snapshot);
    } catch (error) {
      toast('界面初始化失败：' + error, 'error');
    }
  }

  if (window.pywebview && window.pywebview.api) {
    init();
  } else {
    window.addEventListener('pywebviewready', init);
  }
})();
