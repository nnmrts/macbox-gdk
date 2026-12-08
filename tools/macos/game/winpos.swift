import CoreGraphics
let l = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as! [[String: Any]]
for w in l { let o = w["kCGWindowOwnerName"] as? String ?? ""; let n = w["kCGWindowName"] as? String ?? ""
  if o.lowercased().contains("wine") || n == "Americas" { let b = w["kCGWindowBounds"] as! [String: Any]; print(o, "|", n, "|", b["X"]!, b["Y"]!, b["Width"]!, b["Height"]!) } }
