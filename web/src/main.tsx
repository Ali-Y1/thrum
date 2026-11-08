import { QueryClient } from '@tanstack/react-query';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { ApiError } from './api/client';
import { App } from './app/app';
import { Session } from './shared/session';
import './styles/index.css';

function storage(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

const session = new Session(storage());
const queries = new QueryClient({
  defaultOptions: {
    queries: {
      // A refusal (4xx) will not change on a retry; a network error may.
      retry: (count, error) => !(error instanceof ApiError && error.status >= 400 && error.status < 500) && count < 2,
      // The board and the conversation listen to the board; focus adds nothing.
      refetchOnWindowFocus: false,
    },
  },
});
// No read of the user who signed out stays on screen for the next one.
session.onSignedOut = () => queries.clear();

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App session={session} queries={queries} />
  </StrictMode>,
);
