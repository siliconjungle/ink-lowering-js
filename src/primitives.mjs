// Fixed primitives; no cross-invocation host caches.
function __ink_round_even(x){if(!Number.isFinite(x)||Math.abs(x)>=8388608)return x;const a=Math.abs(x),i=Math.floor(a),r=a-i;const y=i+Number(r>0.5||(r===0.5&&i%2===1));return x<0||Object.is(x,-0)?-y:y;}
function __ink_round_even_f64(x){if(!Number.isFinite(x)||Math.abs(x)>=4503599627370496)return x;const a=Math.abs(x),i=Math.floor(a),r=a-i;const y=i+Number(r>0.5||(r===0.5&&i%2===1));return x<0||Object.is(x,-0)?-y:y;}
// Direct BigInt -> binary32 avoids double rounding through binary64.
function __ink_big_float(x){if(x===0n)return 0;const neg=x<0n;if(neg)x=-x;let e=x.toString(2).length-1;if(e<=23)return Number(neg?-x:x);const shift=BigInt(e-23),mask=(1n<<shift)-1n;let q=x>>shift;const rem=x&mask,half=1n<<(shift-1n);if(rem>half||(rem===half&&(q&1n)!==0n))q++;if(q===16777216n){q>>=1n;e++;}if(e>127)return neg?-Infinity:Infinity;return (neg?-1:1)*Number(q)*2**(e-23);}
// A checked fixed-width integer is a Number or BigInt, never undefined.
// The private payload can go directly to a fold. Other uses keep Option.
function __ink_checked_integer(x,t){
 x=Math.trunc(x);
 if(!Number.isFinite(x))return undefined;
 const valid=t==='i32'?x>=-2147483648&&x<2147483648:x>=0&&x<(t==='u32'?4294967296:18446744073709551616);
 return valid?t==='u64'?BigInt(x):x===0?0:x:undefined;
}
function __ink_from_float(x,t){const v=__ink_checked_integer(x,t);return v===undefined?{None:null}:{Some:v};}
function __ink_count(x,n,width){if(width===64){x=BigInt.asUintN(64,x);if(n==='popcount'){let count=0;while(x){x&=x-1n;count++;}return count;}if(x===0n)return 64;if(n==='leading_zeros')return 64-x.toString(2).length;let count=0;while((x&1n)===0n){x>>=1n;count++;}return count;}x>>>=0;if(n==='leading_zeros')return Math.clz32(x);if(n==='trailing_zeros')return x===0?32:31-Math.clz32((x&-x)>>>0);x=x-((x>>>1)&0x55555555);x=(x&0x33333333)+((x>>>2)&0x33333333);return Math.imul((x+(x>>>4))&0x0f0f0f0f,0x01010101)>>>24;}
const __ink_encoder=new TextEncoder(),__ink_decoder=new TextDecoder('utf-8',{fatal:true,ignoreBOM:true});
const __ink_bytes=s=>__ink_encoder.encode(s);
// Count UTF-8 bytes directly; valid Ink strings contain Unicode scalar values.
// Preserve TextEncoder's replacement width for a lone surrogate at trusted hosts.
function __ink_byte_len(s,start=0,end=s.length){let n=0;for(let i=start;i<end;i++){const c=s.charCodeAt(i);if(c<128)n++;else if(c<2048)n+=2;else if(c>=0xd800&&c<=0xdbff&&i+1<end&&s.charCodeAt(i+1)>=0xdc00&&s.charCodeAt(i+1)<=0xdfff){n+=4;i++;}else n+=3;}return n;}
const __ink_boundary=(b,i)=>i<=b.length&&(i===b.length||(b[i]&0xc0)!==0x80);
// ASCII code units have the same offsets and values as their UTF-8 bytes.
// Keep the UTF-8 boundary checks and scalar replacement behavior for other text.
const __ink_non_ascii=/[^\x00-\x7f]/;
// The set contains only immutable source literals. It never learns or
// retains a host string. Dynamic and out-of-budget inputs use the scan.
const __ink_ascii_literals=new Set(__ink_text);
function __ink_ascii(s){
  return (s.length>=64&&__ink_ascii_literals.has(s))||!__ink_non_ascii.test(s);
}
// An immediate fold can branch on the byte without constructing an Option.
// null distinguishes absence from a zero byte, and even from undefined
// produced by a malformed trusted index on the UTF-8 view.
function __ink_byte_value(s,i){
  if(__ink_ascii(s))return i<s.length?s.charCodeAt(i):null;
  const b=__ink_bytes(s);
  return i<b.length?b[i]:null;
}
function __ink_byte_at(s,i){
  const byte=__ink_byte_value(s,i);
  return byte===null?{None:null}:{Some:byte};
}
function __ink_slice(s,a,z){
  if(a>z)return {None:null};
  if(__ink_ascii(s))return z<=s.length?{Some:s.slice(a,z)}:{None:null};
  const b=__ink_bytes(s);
  return __ink_boundary(b,a)&&__ink_boundary(b,z)?{Some:__ink_decoder.decode(b.subarray(a,z))}:{None:null};
}
function __ink_concat(a,b){const s=a+b;if(__ink_byte_len(s)>4294967295)throw Error('String exceeds U32 byte length');return s;}
function __ink_find(s,needle,from){let unit=0,bytes=0;while(bytes<from&&unit<s.length){const c=s.charCodeAt(unit++);if(c<128)bytes++;else if(c<2048)bytes+=2;else if(c>=0xd800&&c<=0xdbff&&unit<s.length&&s.charCodeAt(unit)>=0xdc00&&s.charCodeAt(unit)<=0xdfff){bytes+=4;unit++;}else bytes+=3;}if(bytes!==from)return {None:null};const at=s.indexOf(needle,unit);return at<0?{None:null}:{Some:bytes+__ink_byte_len(s,unit,at)};}

function __ink_int_from_float(x){return Number.isFinite(x)?{Some:BigInt(Math.trunc(x))}:{None:null};}
function __ink_f64_from_decimal(text) {
  if (!text.length || /[^0-9eE.+-]/.test(text)) return {None:null};
  const number = Number(text);
  return Number.isFinite(number) ? {Some:number} : {None:null};
}
