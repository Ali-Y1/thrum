import { ArrowLeft } from 'lucide-react';
import { useLocation, useNavigate } from 'react-router-dom';
import { IconButton } from './common';

/** Back where the user came from, or to the board when the page was opened directly. */
export function useBack(fallback = '/') {
  const navigate = useNavigate();
  const location = useLocation();
  return () => {
    if (location.key !== 'default') navigate(-1);
    else navigate(fallback, { replace: true });
  };
}

export function BackButton({ fallback = '/' }: { fallback?: string }) {
  const back = useBack(fallback);
  return <IconButton icon={ArrowLeft} label="Back" onClick={back} testId="back" />;
}
