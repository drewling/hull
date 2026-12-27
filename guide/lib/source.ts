import { loader } from 'fumadocs-core/source';
import { defineDocs } from 'fumadocs-mdx/macro';
import { metaSchema, pageSchema } from 'fumadocs-core/source/schema';

const docs = defineDocs({
  dir: 'content',
  // seoTitle names the task in search results; title stays short in the sidebar.
  docs: { schema: pageSchema.extend({ seoTitle: pageSchema.shape.title.optional() }) },
  meta: { schema: metaSchema },
});

export const source = loader({ baseUrl: '/', source: docs.toFumadocsSource() });
