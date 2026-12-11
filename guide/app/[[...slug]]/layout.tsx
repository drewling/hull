import { source } from '@/lib/source';
import { DocsLayout } from 'fumadocs-ui/layouts/docs';

export default function Layout({ children }: LayoutProps<'/[[...slug]]'>) {
  return (
    <DocsLayout
      tree={source.getPageTree()}
      nav={{ title: 'Hull', url: 'https://drewling.github.io/hull/' }}
      links={[{ text: 'Download', url: 'https://github.com/drewling/hull/releases' }]}
      githubUrl="https://github.com/drewling/hull"
    >
      {children}
    </DocsLayout>
  );
}
