import { source } from '@/lib/source';
import { DocsLayout } from 'fumadocs-ui/layouts/docs';
import { Logo } from '@/components/logo';

export default function Layout({ children }: LayoutProps<'/[[...slug]]'>) {
  return (
    <DocsLayout
      tree={source.getPageTree()}
      nav={{ title: <Logo />, url: 'https://drewling.github.io/hull/' }}
      links={[{ text: 'Download', url: 'https://github.com/drewling/hull/releases' }]}
      githubUrl="https://github.com/drewling/hull"
    >
      {children}
    </DocsLayout>
  );
}
