import { createMDX } from 'fumadocs-mdx/next';

/** @type {import('next').NextConfig} */
const config = {
  // Static export, served by GitHub Pages at https://drewling.github.io/hull/docs/.
  output: 'export',
  basePath: '/hull/docs',
  trailingSlash: true,
  reactStrictMode: true,
};

export default createMDX()(config);
