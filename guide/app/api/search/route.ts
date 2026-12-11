import { source } from '@/lib/source';
import { createFromSource } from 'fumadocs-core/search/server';

export const revalidate = false;

// Exported at build time; the browser downloads this index and searches it locally.
export const { staticGET: GET } = createFromSource(source, { language: 'english' });
