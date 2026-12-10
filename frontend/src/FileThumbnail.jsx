import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  getThumbnailEndpointUrl,
  getPreviewSource,
  isTauri,
  prepareDesktopThumbnail,
  saveThumbnailBytes,
} from './api';
import {
  generateThumbnailBytesFromSource,
  isThumbnailCandidate,
  runWithThumbSlot,
} from './thumbnail';

const MAX_LAZY_CLIENT_BYTES = {
  image: 35 * 1024 * 1024,
  pdf: 15 * 1024 * 1024,
  video: 30 * 1024 * 1024,
};

function FileThumbnailInner({ file, kind, variant, fallbackIcon }) {
  const fileId = file?.id;
  const fileName = file?.name;
  const fileSize = file?.size;
  const hostRef = useRef(null);
  const objectUrlRef = useRef(null);
  const attemptedLazyRef = useRef(false);

  const [inView, setInView] = useState(typeof IntersectionObserver === 'undefined');
  const [thumbSrc, setThumbSrc] = useState(() =>
    !isTauri() && typeof IntersectionObserver === 'undefined' && fileId
      ? getThumbnailEndpointUrl(fileId, fileName)
      : null
  );
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const node = hostRef.current;
    if (!node || typeof IntersectionObserver === 'undefined') return undefined;

    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          setInView(true);
          if (!isTauri() && fileId) {
            setThumbSrc(getThumbnailEndpointUrl(fileId, fileName));
          }
          observer.disconnect();
        }
      },
      { rootMargin: '240px' }
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, [fileId, fileName]);

  useEffect(() => {
    return () => {
      if (objectUrlRef.current) {
        URL.revokeObjectURL(objectUrlRef.current);
        objectUrlRef.current = null;
      }
    };
  }, []);

  const tryLazyClientThumb = useCallback(async () => {
    if (attemptedLazyRef.current || !kind || !fileId) {
      setFailed(true);
      return;
    }
    attemptedLazyRef.current = true;

    const maxBytes = MAX_LAZY_CLIENT_BYTES[kind] || 15 * 1024 * 1024;
    if (typeof fileSize === 'number' && fileSize > maxBytes) {
      setFailed(true);
      return;
    }

    try {
      const bytes = await runWithThumbSlot(async () => {
        const preview = await getPreviewSource(fileId, fileName);
        if (!preview?.url) return null;
        return await generateThumbnailBytesFromSource(preview.url, fileName);
      });

      if (!bytes || bytes.length === 0) {
        setFailed(true);
        return;
      }

      await saveThumbnailBytes(fileId, bytes).catch(() => {});
      const blobUrl = URL.createObjectURL(new Blob([bytes], { type: 'image/jpeg' }));
      if (objectUrlRef.current) URL.revokeObjectURL(objectUrlRef.current);
      objectUrlRef.current = blobUrl;
      setThumbSrc(blobUrl);
      setFailed(false);
    } catch {
      setFailed(true);
    }
  }, [kind, fileId, fileName, fileSize]);

  useEffect(() => {
    if (!inView || !isTauri() || !fileId) return undefined;
    let cancelled = false;

    const resolveDesktopThumb = async () => {
      try {
        const url = await prepareDesktopThumbnail(fileId, fileName);
        if (!cancelled) setThumbSrc(url);
      } catch {
        if (!cancelled) {
          await tryLazyClientThumb();
        }
      }
    };

    resolveDesktopThumb();
    return () => {
      cancelled = true;
    };
  }, [inView, fileId, fileName, tryLazyClientThumb]);

  const handleImgError = () => {
    if (!isTauri()) {
      tryLazyClientThumb();
    } else {
      setFailed(true);
    }
  };

  if (failed || !thumbSrc) {
    return (
      <div
        ref={hostRef}
        className={variant === 'row' ? 'list-icon' : 'file-icon'}
      >
        {fallbackIcon}
      </div>
    );
  }

  if (variant === 'row') {
    return (
      <div ref={hostRef} className="list-thumb-box">
        <img
          src={thumbSrc}
          alt={file.name}
          loading="lazy"
          className={`list-thumb-img ${kind === 'pdf' ? 'is-pdf' : ''}`}
          onError={handleImgError}
        />
      </div>
    );
  }

  return (
    <div ref={hostRef} className="file-thumb-frame">
      <img
        src={thumbSrc}
        alt={file.name}
        loading="lazy"
        className={`file-thumb-img ${kind === 'pdf' ? 'is-pdf' : ''}`}
        onError={handleImgError}
      />
      {(kind === 'video' || kind === 'pdf') && (
        <span className="file-thumb-badge">{kind === 'video' ? 'VIDEO' : 'PDF'}</span>
      )}
    </div>
  );
}

export default function FileThumbnail({ file, variant = 'card', fallbackIcon }) {
  const kind = file?.node_type === 'Directory' || file?.isUploading
    ? null
    : isThumbnailCandidate(file?.name);

  if (!kind) {
    return (
      <div
        className={
          variant === 'row'
            ? `list-icon ${file?.node_type === 'Directory' ? 'is-folder' : ''}`
            : `file-icon ${file?.node_type === 'Directory' ? 'is-folder' : ''}`
        }
      >
        {fallbackIcon}
      </div>
    );
  }

  return (
    <FileThumbnailInner
      key={`${file?.id || file?.name}-${file?.size || 0}`}
      file={file}
      kind={kind}
      variant={variant}
      fallbackIcon={fallbackIcon}
    />
  );
}
