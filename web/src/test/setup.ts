import '@testing-library/jest-dom/vitest';
import { configure } from '@testing-library/react';

// How long `findBy…` and `waitFor` wait; a busy machine needs more than the default second.
configure({ asyncUtilTimeout: 10_000 });
