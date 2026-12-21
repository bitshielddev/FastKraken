pub fn read_vec<T: Copy>(bytes: &[u8]) -> Vec<T> {
    let count = bytes.len() / std::mem::size_of::<T>();
    let mut items = Vec::<T>::with_capacity(count);
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), items.as_mut_ptr() as *mut u8, count * std::mem::size_of::<T>());
        items.set_len(count);
    }
    items
}
