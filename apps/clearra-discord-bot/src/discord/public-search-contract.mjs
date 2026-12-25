import { activeDiscordSearchCapabilities } from "./capability-registry.mjs";

// Every executable capability has exactly one route and one result authority.
export const DISCORD_PUBLIC_SEARCH_CONTRACT = Object.freeze(
  activeDiscordSearchCapabilities().map(capability => {
    const route = capability.canonical;
    const kind = route.publicResultKind ?? capability.publicResultKind;
    return row(route.resultAuthorityId ?? kind, kind, capability, route);
  }),
);

export const DISCORD_HIDDEN_TEXT_SEARCH_CONTRACT = Object.freeze([]);

function row(id, publicResultKind, capability, route = null) {
  const problemContractId = route?.problemContractId ?? capability.problemContractId;
  const resultContractId = route?.resultContractId ?? capability.resultContractId;
  const effectClasses = route?.effectClasses ?? capability.effectClasses;
  const engineKinds = route?.engineKinds ?? capability.engineKinds;
  return Object.freeze({
    id,
    publicResultKind,
    capabilityId: capability.id,
    problemContractId,
    resultContractId,
    algorithmFamily: capability.algorithmFamily,
    effectClasses: Object.freeze([...effectClasses]),
    productTimeoutClass: capability.timeoutClass,
    timeoutClass: capability.timeoutClass,
    engineKinds: Object.freeze([...engineKinds]),
    telemetryIdentity: capability.telemetryIdentity,
    loweringAuthority: capability.loweringAuthority,
    resultKey: publicResultKind.replaceAll("-", "_"),
  });
}
