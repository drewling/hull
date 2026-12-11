import { RootProvider } from 'fumadocs-ui/provider/next';
import SearchDialog from '@/components/search';
import './global.css';

export const metadata = {
  title: { template: '%s | Hull guide', default: 'Hull guide' },
  description: 'How to install Hull, connect a provider and run a team of AI agents on your Mac.',
};

export default function Layout({ children }: LayoutProps<'/'>) {
  return (
    <html lang="en" suppressHydrationWarning>
      <body className="flex flex-col min-h-screen">
        <RootProvider search={{ SearchDialog }}>{children}</RootProvider>
      </body>
    </html>
  );
}
