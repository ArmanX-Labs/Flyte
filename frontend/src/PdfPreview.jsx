import React, { useEffect, useRef, useState } from 'react';
import * as pdfjsLib from 'pdfjs-dist';
import pdfWorkerUrl from 'pdfjs-dist/build/pdf.worker.min.mjs?url';

pdfjsLib.GlobalWorkerOptions.workerSrc = pdfWorkerUrl;

export default function PdfPreview({ url, fileName, onDownload }) {
  const containerRef = useRef(null);
  const [status, setStatus] = useState({ loading: true, error: '', pageCount: 0 });

  useEffect(() => {
    let cancelled = false;
    const controller = new AbortController();
    const container = containerRef.current;

    const loadPdf = async () => {
      setStatus({ loading: true, error: '', pageCount: 0 });
      if (container) container.innerHTML = '';

      try {
        const res = await fetch(url, { signal: controller.signal });
        if (!res.ok) {
          const text = await res.text().catch(() => '');
          throw new Error(text || `Failed to load PDF (${res.status})`);
        }
        const buf = await res.arrayBuffer();
        if (cancelled) return;

        const loadingTask = pdfjsLib.getDocument({ data: buf });
        const pdf = await loadingTask.promise;
        if (cancelled) {
          await pdf.destroy();
          return;
        }

        setStatus({ loading: false, error: '', pageCount: pdf.numPages });

        const targetWidth = Math.max(280, (container?.clientWidth || 720) - 24);
        const dpr = Math.min(window.devicePixelRatio || 1, 2);

        for (let pageNum = 1; pageNum <= pdf.numPages; pageNum++) {
          if (cancelled) break;
          const page = await pdf.getPage(pageNum);
          if (cancelled) break;

          const baseViewport = page.getViewport({ scale: 1 });
          const cssScale = targetWidth / baseViewport.width;
          const viewport = page.getViewport({ scale: cssScale * dpr });

          const canvas = document.createElement('canvas');
          canvas.className = 'pdf-page-canvas';
          canvas.width = Math.floor(viewport.width);
          canvas.height = Math.floor(viewport.height);
          canvas.style.width = `${Math.floor(baseViewport.width * cssScale)}px`;
          canvas.style.height = `${Math.floor(baseViewport.height * cssScale)}px`;

          const ctx = canvas.getContext('2d');
          if (!ctx) continue;

          if (container && !cancelled) {
            container.appendChild(canvas);
          }

          await page.render({ canvasContext: ctx, viewport }).promise;
        }
      } catch (err) {
        if (cancelled || err?.name === 'AbortError') return;
        setStatus({
          loading: false,
          error: err?.message || 'Unable to render PDF inline.',
          pageCount: 0,
        });
      }
    };

    loadPdf();

    return () => {
      cancelled = true;
      controller.abort();
      if (container) container.innerHTML = '';
    };
  }, [url]);

  if (status.error) {
    return (
      <div className="pdf-fallback">
        <p style={{ color: 'var(--text-primary)', fontWeight: 500, margin: '0 0 6px 0' }}>
          {fileName}
        </p>
        <p style={{ color: 'var(--danger)', fontSize: '0.84rem', margin: '0 0 14px 0' }}>
          {status.error}
        </p>
        {onDownload && (
          <button type="button" className="btn btn-primary" onClick={onDownload}>
            Download / Open PDF
          </button>
        )}
      </div>
    );
  }

  return (
    <div className="pdf-viewer-wrap">
      {status.loading && (
        <div className="pdf-status-pill">Rendering PDF...</div>
      )}
      {!status.loading && status.pageCount > 0 && (
        <div className="pdf-status-pill">
          {status.pageCount} {status.pageCount === 1 ? 'page' : 'pages'}
        </div>
      )}
      <div ref={containerRef} className="pdf-pages-scroll" />
    </div>
  );
}
