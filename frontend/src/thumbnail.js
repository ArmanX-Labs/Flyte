import * as pdfjsLib from 'pdfjs-dist';
import pdfWorkerUrl from 'pdfjs-dist/build/pdf.worker.min.mjs?url';

pdfjsLib.GlobalWorkerOptions.workerSrc = pdfWorkerUrl;

const MAX_THUMB_DIM = 360;
const JPEG_QUALITY = 0.82;

export function isThumbnailCandidate(name) {
  const ext = (name || '').split('.').pop().toLowerCase();
  if (['jpg', 'jpeg', 'png', 'webp', 'gif', 'heic'].includes(ext)) return 'image';
  if (['mp4', 'm4v', 'mov', 'webm'].includes(ext)) return 'video';
  if (ext === 'pdf') return 'pdf';
  return null;
}

// Serialize heavy lazy client thumbnail work (PDF/video) to at most 2 concurrent tasks
const pendingQueue = [];
let activeSlots = 0;

export function runWithThumbSlot(fn) {
  return new Promise((resolve, reject) => {
    const start = async () => {
      activeSlots++;
      try {
        resolve(await fn());
      } catch (e) {
        reject(e);
      } finally {
        activeSlots--;
        const next = pendingQueue.shift();
        if (next) next();
      }
    };

    if (activeSlots < 2) {
      start();
    } else {
      pendingQueue.push(start);
    }
  });
}

function canvasToJpegBytes(canvas) {
  return new Promise((resolve, reject) => {
    canvas.toBlob(
      async (blob) => {
        if (!blob) {
          reject(new Error('Failed to encode JPEG thumbnail'));
          return;
        }
        try {
          resolve(new Uint8Array(await blob.arrayBuffer()));
        } catch (err) {
          reject(err);
        }
      },
      'image/jpeg',
      JPEG_QUALITY
    );
  });
}

function computeScaledDimensions(srcW, srcH) {
  if (!srcW || !srcH) return { width: MAX_THUMB_DIM, height: MAX_THUMB_DIM };
  const scale = Math.min(1, MAX_THUMB_DIM / Math.max(srcW, srcH));
  return {
    width: Math.max(1, Math.round(srcW * scale)),
    height: Math.max(1, Math.round(srcH * scale)),
  };
}

async function generateImageThumbBytes(objectOrRemoteUrl) {
  return await new Promise((resolve, reject) => {
    const img = new Image();
    img.crossOrigin = 'anonymous';
    const timer = setTimeout(() => reject(new Error('Image thumbnail timeout')), 6000);

    img.onload = async () => {
      clearTimeout(timer);
      try {
        const { width, height } = computeScaledDimensions(img.naturalWidth, img.naturalHeight);
        const canvas = document.createElement('canvas');
        canvas.width = width;
        canvas.height = height;
        const ctx = canvas.getContext('2d');
        if (!ctx) {
          reject(new Error('No 2d context'));
          return;
        }
        ctx.drawImage(img, 0, 0, width, height);
        resolve(await canvasToJpegBytes(canvas));
      } catch (e) {
        reject(e);
      }
    };

    img.onerror = () => {
      clearTimeout(timer);
      reject(new Error('Failed to load image for thumbnail'));
    };
    img.src = objectOrRemoteUrl;
  });
}

async function generateVideoThumbBytes(objectOrRemoteUrl) {
  return await new Promise((resolve, reject) => {
    const video = document.createElement('video');
    video.muted = true;
    video.playsInline = true;
    video.preload = 'metadata';
    video.crossOrigin = 'anonymous';

    let settled = false;
    const cleanup = () => {
      video.removeAttribute('src');
      video.load();
    };
    const fail = (msg) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      cleanup();
      reject(new Error(msg));
    };

    const timer = setTimeout(() => fail('Video thumbnail timeout'), 7000);

    video.onloadeddata = () => {
      const targetTime = Number.isFinite(video.duration) && video.duration > 0
        ? Math.min(1.0, video.duration * 0.25)
        : 0.1;
      try {
        video.currentTime = targetTime;
      } catch {
        // Fallback immediately to current frame if seeking isn't supported
        video.onseeked?.();
      }
    };

    video.onseeked = async () => {
      if (settled) return;
      try {
        const { width, height } = computeScaledDimensions(video.videoWidth, video.videoHeight);
        const canvas = document.createElement('canvas');
        canvas.width = width;
        canvas.height = height;
        const ctx = canvas.getContext('2d');
        if (!ctx) {
          fail('No 2d context');
          return;
        }
        ctx.drawImage(video, 0, 0, width, height);
        const bytes = await canvasToJpegBytes(canvas);
        settled = true;
        clearTimeout(timer);
        cleanup();
        resolve(bytes);
      } catch (e) {
        fail(e?.message || 'Failed to capture video frame');
      }
    };

    video.onerror = () => fail('Unsupported video codec for thumbnail');
    video.src = objectOrRemoteUrl;
  });
}

async function generatePdfThumbBytes(sourceOrUrl) {
  let buf;
  if (sourceOrUrl instanceof Blob) {
    buf = await sourceOrUrl.arrayBuffer();
  } else {
    const res = await fetch(sourceOrUrl);
    if (!res.ok) {
      throw new Error(`Failed to fetch PDF (${res.status})`);
    }
    buf = await res.arrayBuffer();
  }

  const pdf = await pdfjsLib.getDocument({ data: buf }).promise;
  try {
    const page = await pdf.getPage(1);
    const base = page.getViewport({ scale: 1 });
    const scale = Math.min(1.5, MAX_THUMB_DIM / Math.max(base.width, base.height));
    const viewport = page.getViewport({ scale });

    const canvas = document.createElement('canvas');
    canvas.width = Math.max(1, Math.floor(viewport.width));
    canvas.height = Math.max(1, Math.floor(viewport.height));
    const ctx = canvas.getContext('2d');
    if (!ctx) {
      throw new Error('No 2d context');
    }

    ctx.fillStyle = '#ffffff';
    ctx.fillRect(0, 0, canvas.width, canvas.height);

    await page.render({ canvasContext: ctx, viewport }).promise;
    return await canvasToJpegBytes(canvas);
  } finally {
    await pdf.destroy();
  }
}

/**
 * Generates a compact 360px JPEG thumbnail (`Uint8Array`) from a local `File`/`Blob` or URL.
 * Returns `null` if the filetype is unsupported or thumbnail generation fails.
 */
export async function generateThumbnailBytesFromSource(source, fileName) {
  const kind = isThumbnailCandidate(fileName);
  if (!kind || !source) return null;

  const isBlob = source instanceof Blob;
  const srcUrl = isBlob ? URL.createObjectURL(source) : source;
  try {
    if (kind === 'image') return await generateImageThumbBytes(srcUrl);
    if (kind === 'video') return await generateVideoThumbBytes(srcUrl);
    if (kind === 'pdf') return await generatePdfThumbBytes(isBlob ? source : srcUrl);
    return null;
  } catch {
    return null;
  } finally {
    if (isBlob) {
      URL.revokeObjectURL(srcUrl);
    }
  }
}
