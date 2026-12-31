import { createRoot } from 'react-dom/client';
import { ProgressWindow } from './ProgressWindow.tsx';

// StrictMode would mount the progress listener and 100 ms redraw timer twice in development.
createRoot(document.getElementById('root')!).render(<ProgressWindow />);
