import { generateThumbnailBytesFromSource, isThumbnailCandidate } from './thumbnail';

export const DEFAULT_CLOUD_SERVER_URL = 'https://space.armanx.online';

export const isTauri = () => {
  if (typeof window === 'undefined') return false;
  return Boolean(
    window.__TAURI__ ||
    window.__TAURI_METADATA__ ||
    window.location.protocol === 'tauri:' ||
    window.location.hostname === 'tauri.localhost'
  );
};

export const isCapacitor = () => {
  if (typeof window === 'undefined') return false;
  return Boolean(
    window.Capacitor?.isNativePlatform?.() ||
    window.Capacitor !== undefined ||
    window.location.protocol === 'capacitor:' ||
    (window.location.protocol === 'http:' && window.location.hostname === 'localhost' && !isTauri() && (!window.location.port || window.location.port === '80'))
  );
};

export const getServerUrl = () => {
  const custom = localStorage.getItem('space_server_url') || localStorage.getItem('flyte_server_url');
  if (custom) return custom;

  if (typeof import.meta !== 'undefined' && import.meta.env && import.meta.env.VITE_BACKEND_URL) {
    return import.meta.env.VITE_BACKEND_URL.replace(/\/+$/, '');
  }

  if (isTauri()) {
    return 'http://127.0.0.1:3000';
  }

  if (isCapacitor()) {
    return DEFAULT_CLOUD_SERVER_URL;
  }

  return '';
};

export const setServerUrl = (url) => {
  if (url) {
    url = url.trim();
    if (!url.startsWith('http://') && !url.startsWith('https://')) {
      const isLocal = /^(\d{1,3}\.){3}\d{1,3}(:\d+)?$/.test(url) || url.startsWith('localhost');
      url = (isLocal ? 'http://' : 'https://') + url;
    }
    url = url.replace(/\/+$/, '');
    localStorage.setItem('space_server_url', url);
    localStorage.setItem('flyte_server_url', url);
  } else {
    localStorage.removeItem('space_server_url');
    localStorage.removeItem('flyte_server_url');
  }
};

export async function parseApiResponse(res) {
  const text = await res.text();
  let data;
  try {
    data = text ? JSON.parse(text) : {};
  } catch {
    if (text.trim().startsWith('<') || text.includes('<!DOCTYPE') || text.includes('<!doctype')) {
      const hint = isCapacitor()
        ? 'Could not connect to Space backend. Please configure your Server URL below (e.g. http://192.168.1.x:3000 or your hosted server URL).'
        : 'Could not connect to Space backend. Please make sure the Space server is running.';
      throw new Error(hint);
    }
    throw new Error(text || `Invalid server response (${res.status})`);
  }

  if (!res.ok) {
    const msg = data && (data.error || data.message || (typeof data === 'string' ? data : null));
    const err = new Error(msg || text || `Request failed with status ${res.status}`);
    err.status = res.status;
    throw err;
  }

  return data;
}

const getToken = () =>
  localStorage.getItem('space_token') ||
  localStorage.getItem('flyte_token') ||
  localStorage.getItem('mycloud_token') ||
  '';

async function invokeOrFetch(tauriCmd, tauriArgs, httpPath, options = {}) {
  const token = getToken();
  if (isTauri()) {
    const { invoke } = window.__TAURI__.tauri;
    return await invoke(tauriCmd, { token, ...tauriArgs });
  }

  const headers = {
    'Authorization': `Bearer ${token}`,
    ...(options.headers || {}),
  };
  if (options.jsonBody !== undefined) {
    headers['Content-Type'] = 'application/json';
  }

  const res = await fetch(`${getServerUrl()}${httpPath}`, {
    method: options.method || 'GET',
    headers,
    body: options.jsonBody !== undefined ? JSON.stringify(options.jsonBody) : options.body,
  });
  return await parseApiResponse(res);
}

export async function sendAuthCode(phone) {
  if (isTauri()) {
    const { invoke } = window.__TAURI__.tauri;
    return await invoke('auth_send_code', { phone });
  }
  const res = await fetch(`${getServerUrl()}/api/auth/send_code`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ phone }),
  });
  return await parseApiResponse(res);
}

export async function signIn(phone, code) {
  if (isTauri()) {
    const { invoke } = window.__TAURI__.tauri;
    return await invoke('auth_sign_in', { phone, code });
  }
  const res = await fetch(`${getServerUrl()}/api/auth/sign_in`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ phone, code }),
  });
  return await parseApiResponse(res);
}

export async function checkPassword(phone, password) {
  if (isTauri()) {
    const { invoke } = window.__TAURI__.tauri;
    return await invoke('auth_check_password', { phone, password });
  }
  const res = await fetch(`${getServerUrl()}/api/auth/check_password`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ phone, password }),
  });
  return await parseApiResponse(res);
}

export async function checkAuthStatus(token) {
  if (isTauri()) {
    const { invoke } = window.__TAURI__.tauri;
    return await invoke('auth_status', { token });
  }
  const res = await fetch(`${getServerUrl()}/api/auth/status`, {
    headers: { 'Authorization': `Bearer ${token}` },
  });
  const data = await parseApiResponse(res);
  return Boolean(data.authorized);
}

export async function logout() {
  const token = getToken();
  try {
    if (token) {
      if (isTauri()) {
        const { invoke } = window.__TAURI__.tauri;
        await invoke('auth_logout', { token });
      } else {
        await fetch(`${getServerUrl()}/api/auth/logout`, {
          method: 'POST',
          headers: { 'Authorization': `Bearer ${token}` },
        });
      }
    }
  } catch {
    // Always clear local session even if server is unreachable
  } finally {
    localStorage.removeItem('space_token');
    localStorage.removeItem('flyte_token');
    localStorage.removeItem('mycloud_token');
  }
}

export async function listDirectory(path) {
  return await invokeOrFetch(
    'list_directory',
    { path },
    `/api/list?path=${encodeURIComponent(path)}`
  );
}

export async function createFolder(path) {
  return await invokeOrFetch(
    'create_folder',
    { path },
    '/api/create_folder',
    { method: 'POST', jsonBody: { path } }
  );
}

export async function deleteItem(path) {
  return await invokeOrFetch(
    'delete_item',
    { path },
    '/api/delete',
    { method: 'POST', jsonBody: { path } }
  );
}

export async function renameItem(path, newName) {
  return await invokeOrFetch(
    'rename_item',
    { path, newName },
    '/api/rename',
    { method: 'POST', jsonBody: { path, newName } }
  );
}

export async function moveItem(sourcePath, destParentPath) {
  return await invokeOrFetch(
    'move_item',
    { sourcePath, destParentPath },
    '/api/move',
    { method: 'POST', jsonBody: { sourcePath, destParentPath } }
  );
}

export async function listFolders() {
  return await invokeOrFetch('list_folders', {}, '/api/folders');
}

export async function listTrash() {
  return await invokeOrFetch('list_trash', {}, '/api/trash');
}

export async function restoreItem(id) {
  return await invokeOrFetch(
    'restore_item',
    { id },
    '/api/trash/restore',
    { method: 'POST', jsonBody: { id } }
  );
}

export async function deletePermanently(id, deleteRemote = true) {
  return await invokeOrFetch(
    'delete_permanently',
    { id, deleteRemote },
    '/api/trash/delete',
    { method: 'POST', jsonBody: { id, deleteRemote } }
  );
}

export async function emptyTrash(deleteRemote = true) {
  return await invokeOrFetch(
    'empty_trash',
    { deleteRemote },
    '/api/trash/empty',
    { method: 'POST', jsonBody: { deleteRemote } }
  );
}

export async function syncNow() {
  return await invokeOrFetch(
    'sync_now',
    {},
    '/api/sync',
    { method: 'POST' }
  );
}

export function getPreviewKind(name) {
  const ext = (name || '').split('.').pop().toLowerCase();
  if (['jpg', 'jpeg', 'png', 'gif', 'webp', 'svg', 'heic'].includes(ext)) return 'image';
  if (['mp4', 'm4v', 'mov', 'webm'].includes(ext)) return 'video';
  if (['mp3', 'm4a', 'wav', 'ogg', 'aac'].includes(ext)) return 'audio';
  if (ext === 'pdf') return 'pdf';
  if (['txt', 'md', 'json', 'log', 'csv', 'js', 'jsx', 'ts', 'tsx', 'rs', 'py', 'css', 'html', 'xml', 'yaml', 'yml', 'toml'].includes(ext)) {
    return 'text';
  }
  return 'other';
}

export async function getPreviewSource(id, name) {
  const token = getToken();
  const kind = getPreviewKind(name);

  if (isTauri()) {
    const { invoke, convertFileSrc } = window.__TAURI__.tauri;
    if (kind === 'text') {
      const text = await invoke('read_text_preview', { token, id });
      return { kind: 'text', text };
    }
    const info = await invoke('prepare_file_preview', { token, id, name });
    const url = convertFileSrc(info.path);
    return { kind, url, size: info.size, mimeType: info.mimeType };
  }

  const safeUrlName = encodeURIComponent((name || 'file').split(/[\\/]/).pop() || 'file');
  const inlineUrl = `${getServerUrl()}/api/file/${encodeURIComponent(id)}/${safeUrlName}?inline=true&token=${encodeURIComponent(token)}`;
  if (kind === 'text') {
    const res = await fetch(inlineUrl);
    if (!res.ok) {
      await parseApiResponse(res);
    }
    const raw = await res.text();
    const text = raw.length > 512 * 1024 ? `${raw.slice(0, 512 * 1024)}\n\n--- Preview truncated at 512 KB ---` : raw;
    return { kind: 'text', text };
  }

  return { kind, url: inlineUrl };
}

export async function downloadFile(id, name) {
  const token = getToken();
  if (isTauri()) {
    const { invoke } = window.__TAURI__.tauri;
    const destPath = await window.__TAURI__.dialog.save({ defaultPath: name });
    if (!destPath) return false;
    await invoke('save_file_copy', { token, id, destPath });
    return true;
  }

  const safeFileName = (name || 'file').split(/[\\/]/).pop() || 'file';
  const downloadUrl = `${getServerUrl()}/api/file/${encodeURIComponent(id)}/${encodeURIComponent(safeFileName)}?token=${encodeURIComponent(token)}`;

  if (window.Capacitor?.isNativePlatform?.()) {
    const { Filesystem, Directory } = await import('@capacitor/filesystem');
    const { Share } = await import('@capacitor/share');
    const safeFile = safeFileName.replace(/[/\\]/g, '_');
    const result = await Filesystem.downloadFile({
      url: downloadUrl,
      path: safeFile,
      directory: Directory.Cache,
      headers: { 'Authorization': `Bearer ${token}` },
    });
    await Share.share({
      title: name,
      url: result.path,
    });
    return true;
  }

  const isIOSBrowser =
    /iPad|iPhone|iPod/.test(navigator.userAgent) ||
    (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
  if (isIOSBrowser) {
    // iOS Safari / PWA handles Content-Disposition attachment reliably via direct navigation
    window.location.assign(downloadUrl);
    return true;
  }

  const a = document.createElement('a');
  a.href = downloadUrl;
  a.download = safeFileName;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  return true;
}

export async function openFile(id, name) {
  const token = getToken();
  if (isTauri()) {
    const { invoke } = window.__TAURI__.tauri;
    return await invoke('open_file', { token, id, name });
  }
  return await downloadFile(id, name);
}

const CHUNKED_UPLOAD_THRESHOLD = 16 * 1024 * 1024;

async function uploadChunkWithRetry(baseUrl, token, uploadId, offset, blobSlice) {
  const maxAttempts = 3;
  for (let attempt = 1; attempt <= maxAttempts; attempt++) {
    try {
      const res = await fetch(
        `${baseUrl}/api/upload/chunk?uploadId=${encodeURIComponent(uploadId)}&offset=${offset}`,
        {
          method: 'POST',
          headers: {
            'Authorization': `Bearer ${token}`,
            'Content-Type': 'application/octet-stream',
          },
          body: blobSlice,
        }
      );
      await parseApiResponse(res);
      return;
    } catch (err) {
      if (attempt === maxAttempts) throw err;
      await new Promise((r) => setTimeout(r, attempt * 1000));
    }
  }
}

export function getThumbnailEndpointUrl(id, name) {
  const token = getToken();
  return `${getServerUrl()}/api/thumbnail/${encodeURIComponent(id)}?name=${encodeURIComponent(name || '')}&token=${encodeURIComponent(token)}`;
}

export async function prepareDesktopThumbnail(id, name) {
  const token = getToken();
  const { invoke, convertFileSrc } = window.__TAURI__.tauri;
  const thumbPath = await invoke('prepare_thumbnail', { token, id, name });
  return convertFileSrc(thumbPath);
}

export async function saveThumbnailBytes(id, bytes) {
  const token = getToken();
  if (isTauri()) {
    const { invoke } = window.__TAURI__.tauri;
    return await invoke('save_thumbnail', { token, id, bytes: Array.from(bytes) });
  }
  const res = await fetch(`${getServerUrl()}/api/thumbnail/${encodeURIComponent(id)}`, {
    method: 'POST',
    headers: {
      'Authorization': `Bearer ${token}`,
      'Content-Type': 'image/jpeg',
    },
    body: bytes,
  });
  await parseApiResponse(res);
}

export async function uploadPhysicalFile(sourcePath, fileObj, fileName, parentPath, onProgress) {
  let thumbSourcePromise = null;
  if (isThumbnailCandidate(fileName)) {
    if (fileObj) {
      thumbSourcePromise = generateThumbnailBytesFromSource(fileObj, fileName);
    } else if (isTauri() && sourcePath) {
      const { convertFileSrc } = window.__TAURI__.tauri;
      thumbSourcePromise = generateThumbnailBytesFromSource(convertFileSrc(sourcePath), fileName);
    }
  }

  const attachThumbIfReady = async (nodeId) => {
    if (!nodeId || !thumbSourcePromise) return;
    try {
      const bytes = await thumbSourcePromise;
      if (bytes && bytes.length > 0) {
        await saveThumbnailBytes(nodeId, bytes);
      }
    } catch {
      // Thumbnail attachment is best-effort and must not fail the upload
    }
  };

  if (isTauri()) {
    const token = getToken();
    const { invoke } = window.__TAURI__.tauri;
    onProgress?.({ stage: 'syncing', percent: 100 });
    const nodeId = await invoke('upload_physical_file', {
      token,
      sourcePath,
      fileName,
      parentPath,
    });
    await attachThumbIfReady(nodeId);
    return nodeId;
  }

  if (fileObj && fileObj.size > CHUNKED_UPLOAD_THRESHOLD) {
    const token = getToken();
    const baseUrl = getServerUrl();
    let uploadId = null;
    let completed = false;

    try {
      const initRes = await fetch(`${baseUrl}/api/upload/init`, {
        method: 'POST',
        headers: {
          'Authorization': `Bearer ${token}`,
          'Content-Type': 'application/json',
        },
        body: JSON.stringify({
          parentPath,
          fileName,
          totalSize: fileObj.size,
        }),
      });
      const initData = await parseApiResponse(initRes);
      uploadId = initData.uploadId;
      const chunkSize = initData.chunkSize || CHUNKED_UPLOAD_THRESHOLD;

      let offset = 0;
      while (offset < fileObj.size) {
        const end = Math.min(offset + chunkSize, fileObj.size);
        const slice = fileObj.slice(offset, end);
        await uploadChunkWithRetry(baseUrl, token, uploadId, offset, slice);
        offset = end;
        const percent = Math.min(99, Math.round((offset / fileObj.size) * 100));
        onProgress?.({ stage: 'uploading', percent, loaded: offset, total: fileObj.size });
      }

      onProgress?.({ stage: 'syncing', percent: 100, loaded: fileObj.size, total: fileObj.size });
      const completeRes = await fetch(`${baseUrl}/api/upload/complete`, {
        method: 'POST',
        headers: {
          'Authorization': `Bearer ${token}`,
          'Content-Type': 'application/json',
        },
        body: JSON.stringify({ uploadId, parentPath, fileName }),
      });
      const completeData = await parseApiResponse(completeRes);
      completed = true;
      await attachThumbIfReady(completeData?.nodeId);

      if (completeData?.jobId) {
        while (true) {
          await new Promise((r) => setTimeout(r, 1500));
          const statusRes = await fetch(
            `${baseUrl}/api/upload/status?jobId=${encodeURIComponent(completeData.jobId)}`,
            { headers: { 'Authorization': `Bearer ${token}` } }
          );
          const statusData = await parseApiResponse(statusRes);
          if (statusData.stage === 'done') {
            return;
          }
          if (statusData.stage === 'error') {
            throw new Error(statusData.error || 'Failed to upload to Telegram');
          }
        }
      }
      return;
    } catch (err) {
      if (uploadId && !completed) {
        fetch(`${baseUrl}/api/upload/abort?uploadId=${encodeURIComponent(uploadId)}`, {
          method: 'DELETE',
          headers: { 'Authorization': `Bearer ${token}` },
        }).catch(() => {});
      }
      throw err;
    }
  }

  onProgress?.({ stage: 'uploading', percent: 50 });
  const formData = new FormData();
  formData.append('parentPath', parentPath);
  formData.append('file', fileObj, fileName);
  const uploadRes = await invokeOrFetch(
    'upload_physical_file',
    {},
    '/api/upload',
    { method: 'POST', body: formData }
  );
  await attachThumbIfReady(uploadRes?.nodeId);
  return uploadRes;
}
