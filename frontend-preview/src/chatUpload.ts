const standardExtension = /\.(pdf|docx|xlsx|csv|tsv|txt|py|md|json|log|yaml|yml|xml)$/i
const unsafeFilename = /[/\\\p{Cc}\u202a-\u202e\u2066-\u2069]/u
// Allow tab and the common line endings in a plain text file.
const binaryControls = /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u

export async function prepareChatUpload(file: File): Promise<File> {
  if (!file.size || file.size > 8 * 1024 * 1024) throw new Error('Choose a file between 1 byte and 8 MB.')
  const original = file.name.trim()
  const standard = standardExtension.test(original)
  const name = standard ? original : original + '.txt'
  if (!original || original.startsWith('.') || unsafeFilename.test(original) || new TextEncoder().encode(name).length > 140) {
    throw new Error('Give the file a short, plain filename and attach it again.')
  }
  if (standard) return original === file.name ? file : new File([file], name, {type:file.type})
  const unsupported = 'This file format cannot be analyzed. Choose a PDF, DOCX, XLSX, or a UTF-8 text file.'
  let text: string
  try {
    text = new TextDecoder('utf-8', {fatal:true}).decode(await file.arrayBuffer())
  } catch {
    throw new Error(unsupported)
  }
  if (binaryControls.test(text)) throw new Error(unsupported)
  return new File([file], name, {type:'text/plain'})
}
