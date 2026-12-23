#!/usr/bin/env node
import { readFileSync } from 'node:fs';
import { open, realpath } from 'node:fs/promises';
import { resolve, relative, isAbsolute, sep } from 'node:path';
import { createInterface } from 'node:readline';
import { initSync, inspect_pdf } from './wasm/structua_inspector_wasm.mjs';

const MAX = 256 * 1024 * 1024;
const legacyVersions = ['2025-11-25', '2025-06-18', '2025-03-26', '2024-11-05'];
const modern = '2026-07-28';
const identity = { name: 'structua-mcp', version: '1.1.0' };
const capabilities = { tools: { listChanged: false } };
const instructions = 'Read-only PDF page-stream diagnostics for explicitly chosen local files; results do not establish PDF/UA conformance.';
const roots = [];
for (let i=2; i<process.argv.length; i++) {
  if (process.argv[i] !== '--root' || !process.argv[i+1]) {
    console.error('usage: structua-mcp [--root DIRECTORY]...'); process.exit(2);
  }
  roots.push(await realpath(resolve(process.argv[++i])));
}
if (!roots.length) roots.push(await realpath(process.cwd()));
initSync({module:readFileSync(new URL('./wasm/structua_inspector_wasm_bg.wasm', import.meta.url))});

const tool = {
  name:'inspect_pdf', title:'Inspect local PDF', description:instructions,
  inputSchema:{type:'object',properties:{path:{type:'string',description:'PDF file within an explicitly configured --root directory.'}},required:['path'],additionalProperties:false},
  annotations:{readOnlyHint:true,destructiveHint:false,idempotentHint:true,openWorldHint:false}
};

function inside(root, file) {
  const rel = relative(root,file);
  return rel !== '' && rel !== '..' && !rel.startsWith('..'+sep) && !isAbsolute(rel);
}

async function inspect(args) {
  if (!args || typeof args.path !== 'string' || !args.path.length || Object.keys(args).some(x=>x!=='path')) throw Error('A single PDF path is required.');
  const target = await realpath(resolve(args.path));
  if (!target.toLowerCase().endsWith('.pdf') || !roots.some(root=>inside(root,target))) throw Error('PDF path is outside configured roots or has the wrong extension.');
  const file = await open(target,'r');
  try {
    const info = await file.stat();
    if (!info.isFile() || info.size > MAX) throw Error('Input must be a regular PDF file of at most 256 MiB.');
    const bytes = new Uint8Array(info.size + 1);
    let offset=0;
    while (offset<bytes.length) {
      const {bytesRead}=await file.read(bytes,offset,bytes.length-offset,offset);
      if (!bytesRead) break;
      offset+=bytesRead;
    }
    if (offset!==info.size) throw Error('PDF changed during reading; retry.');
    return JSON.parse(inspect_pdf(bytes.subarray(0,info.size)));
  } finally { await file.close(); }
}

function send(id, result) { process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result})+'\n'); }
function rpcError(id, code, message, data) {
  process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,error:{code,message,...(data?{data}:{})}})+'\n');
}
function modernResponse(result) {
  return {...result,resultType:'complete',_meta:{'io.modelcontextprotocol/serverInfo':identity}};
}

let negotiatedLegacy = false;
for await (const line of createInterface({input:process.stdin,crlfDelay:Infinity})) {
  let message;
  try { message=JSON.parse(line); } catch { rpcError(null,-32700,'Parse error');continue; }
  if (!message || message.jsonrpc!=='2.0' || typeof message.method!=='string') {rpcError(message?.id??null,-32600,'Invalid request');continue;}
  if (!Object.hasOwn(message,'id')) continue;
  const {id,method,params={}}=message;
  if (method==='server/discover') { send(id,modernResponse({supportedVersions:[modern],capabilities,instructions,ttlMs:0,cacheScope:'private'}));continue; }
  if (method==='initialize') {
    negotiatedLegacy=true;
    const protocolVersion=legacyVersions.includes(params.protocolVersion)?params.protocolVersion:legacyVersions[0];
    send(id,{protocolVersion,capabilities,serverInfo:identity,instructions});continue;
  }
  const declared=params?._meta?.['io.modelcontextprotocol/protocolVersion'];
  const isModern=declared===modern;
  if (declared && !isModern && !legacyVersions.includes(declared)) {rpcError(id,-32022,'Unsupported protocol version',{supportedVersions:[modern,...legacyVersions]});continue;}
  if (!isModern && !negotiatedLegacy && method!=='ping') {rpcError(id,-32600,'Initialize legacy connection or declare modern protocol version.');continue;}
  const respond = value => send(id,isModern?modernResponse(value):value);
  if (method==='ping') {respond({});continue;}
  if (method==='tools/list') {respond(isModern?{tools:[tool],ttlMs:0,cacheScope:'private'}:{tools:[tool]});continue;}
  if (method==='tools/call') {
    if (params.name!==tool.name) {rpcError(id,-32602,'Unknown tool');continue;}
    try {
      const report=await inspect(params.arguments);
      respond({content:[{type:'text',text:JSON.stringify(report)}],structuredContent:report,isError:false});
    } catch(error) {respond({content:[{type:'text',text:String(error.message||error).slice(0,300)}],isError:true});}
    continue;
  }
  rpcError(id,-32601,'Method not found');
}
