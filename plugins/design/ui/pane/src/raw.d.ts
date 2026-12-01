/** A file read as text by the bundler (`import text from './file.js?raw'`). */
declare module '*?raw' {
  const text: string;
  export default text;
}
