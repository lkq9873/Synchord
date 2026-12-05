/** Bundled pictures: Metro resolves them to an asset the Image component reads. */
declare module "*.png" {
  const source: import("react-native").ImageSourcePropType;
  export default source;
}
