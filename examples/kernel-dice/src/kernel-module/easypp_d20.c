// SPDX-License-Identifier: MIT OR GPL-2.0-only
#include <linux/fs.h>
#include <linux/init.h>
#include <linux/miscdevice.h>
#include <linux/module.h>
#include <linux/random.h>
#include <linux/uaccess.h>

/* Each nonempty read returns a fresh d20 roll as one byte. */
static ssize_t d20_read(struct file *file, char __user *buffer, size_t count, loff_t *offset)
{
    u8 roll;

    if (!count)
        return 0;
    roll = get_random_u32_below(20) + 1;
    if (copy_to_user(buffer, &roll, sizeof(roll)))
        return -EFAULT;
    return sizeof(roll);
}

static const struct file_operations d20_operations = {
    .owner = THIS_MODULE,
    .read = d20_read,
    .open = nonseekable_open,
};

static struct miscdevice d20_device = {
    .minor = MISC_DYNAMIC_MINOR,
    .name = "easypp-d20",
    .fops = &d20_operations,
    .mode = 0444,
};

static int __init d20_init(void)
{
    return misc_register(&d20_device);
}

static void __exit d20_exit(void)
{
    misc_deregister(&d20_device);
}

module_init(d20_init);
module_exit(d20_exit);
MODULE_LICENSE("Dual MIT/GPL");
MODULE_DESCRIPTION("Read-only d20 dice device for the easypp example");
