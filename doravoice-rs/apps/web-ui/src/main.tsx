import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './index.css';
import { App } from './App.tsx';

// Mark overlay view synchronously before first paint so frame 0 is 100% transparent (P0-2 fix).
if (
  typeof window !== 'undefined' &&
  new URLSearchParams(window.location.search).get('view') === 'overlay'
) {
  document.documentElement.dataset.view = 'overlay';
}

const rootEl = document.getElementById('root');
if (rootEl) {
  createRoot(rootEl).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}
